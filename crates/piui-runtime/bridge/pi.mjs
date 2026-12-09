export async function createPiAdapter(config, emit, _coordinatorRequest, _boardRequest, sidekickRequest) {
  const { spawn } = await import("node:child_process");
  const { createHash, randomUUID } = await import("node:crypto");
  const { stat, mkdtemp, writeFile, rm } = await import("node:fs/promises");
  const { join, resolve: resolvePath, isAbsolute: isAbsolutePath } = await import("node:path");

  const fail = (code, safeMessage) => Object.assign(new Error(code), { bridgeCode: code, safeMessage });
  const isMaterialized = async (nativePath) => {
    if (!nativePath) return false;
    try { return (await stat(nativePath)).isFile(); }
    catch { return false; }
  };
  // The Nano lane (harness "nano") drives the same upstream Pi against a
  // host-owned agent directory and a local relay. Everything it adds is gated
  // on `nano`; the Pi lane below is unchanged.
  const nano = config.harness === "nano";
  const nanoSidekick = nano && Array.isArray(config.hostTools)
    && config.hostTools.length === 1 && config.hostTools[0] === "sidekick" && typeof sidekickRequest === "function";
  const nanoProvider = nano && config.model ? config.model.provider : "nano";
  if (config.harness !== "pi" && !nano) throw fail("wrong-harness", "The Pi adapter received an invalid harness configuration.");
  // The per-session relay key reaches this bridge only through its own
  // process environment (`PIUI_NANO_RELAY_KEY`, set by the host for this one
  // bridge), never through the initialize frame. It is read once and removed
  // at once, so nothing else in this process inherits it; it goes on only to
  // the Pi child, as `NANO_RELAY_KEY`.
  let nanoRelayKey;
  if (nano) {
    nanoRelayKey = process.env.PIUI_NANO_RELAY_KEY;
    delete process.env.PIUI_NANO_RELAY_KEY;
    const lane = config.nano;
    const text = (value) => typeof value === "string" && value.length > 0 && !value.includes("\0");
    if (!lane || typeof lane !== "object" || Array.isArray(lane) || !text(lane.agentDir) || !text(nanoRelayKey)
      || Object.hasOwn(lane, "relayKey")
      || !(lane.guardExtension === null || (text(lane.guardExtension) && isAbsolutePath(lane.guardExtension)))
      || !isAbsolutePath(lane.agentDir)) {
      throw fail("invalid-request", "The Nano runtime configuration is incomplete.");
    }
    // A reopened or resumed session may come without a model: Pi then keeps
    // the one the session recorded (checked to be a Nano model after start).
    if (config.model != null && ((nanoProvider !== "nano" && !/^nano-external-[a-f0-9]{32}$/u.test(nanoProvider)) || !text(config.model.id))) {
      throw fail("unsupported-settings", "The Nano session model source is invalid.");
    }
    if (config.thinkingLevel) throw fail("unsupported-settings", "Nano models have no thinking levels.");
    if (config.hostTools !== undefined && (!Array.isArray(config.hostTools)
      || (config.hostTools.length !== 0 && !nanoSidekick))) {
      throw fail("unsupported-policy", "Nano can load only the declared Fusion sidekick tool.");
    }
    // Without the guard the native permission mode would run bash, write and
    // edit unasked; refuse instead of starting open.
    if (lane.guardExtension === null && config.permissionMode === "native") {
      throw fail("unsupported-policy", "The Nano approval guard is missing.");
    }
  }
  if (config.resourceRules?.length) throw fail("unsupported-resource-policy", "Pi RPC does not expose per-session skill or MCP filtering.");
  // Session MCP servers (plugin servers, Computer Use): stdio servers the host
  // resolved for an ordinary Pi chat. Pi 1.4.0 connects them itself after a
  // host-written extension registers them for this session only.
  const pluginMcpServers = config.pluginMcpServers ?? [];
  if (!Array.isArray(pluginMcpServers) || pluginMcpServers.length > 16 || pluginMcpServers.some((server) => server === null || typeof server !== "object"
    || typeof server.name !== "string" || !/^[a-z0-9_-]{1,64}$/.test(server.name) || server.name === "piui-workspace"
    || typeof server.command !== "string" || !isAbsolutePath(server.command)
    || !Array.isArray(server.args) || server.args.some((arg) => typeof arg !== "string"))
    || new Set(pluginMcpServers.map((server) => server.name.replaceAll("-", "_"))).size !== pluginMcpServers.length) {
    throw fail("unsupported-settings", "The plugin MCP servers for this chat are invalid.");
  }
  if (pluginMcpServers.length && (nano || config.coordination === true || config.allowedTools !== undefined)) {
    throw fail("unsupported-settings", "Plugin MCP servers are only for ordinary Pi chats.");
  }
  if (typeof config.runtimeProgram !== "string" || !Array.isArray(config.runtimeArgs)) {
    throw fail("runtime-unavailable", "The Pi runtime is not installed.");
  }

  let nativeModelFeatures;
  try {
    const { createRequire } = await import("node:module");
    const { pathToFileURL } = await import("node:url");
    const { readFile } = await import("node:fs/promises");
    const { isAbsolute } = await import("node:path");
    const entry = config.runtimeArgs.find(value => typeof value === "string" && isAbsolute(value) && value.endsWith(".js"));
    if (entry) for (const base of createRequire(entry).resolve.paths("@earendil-works/pi-ai") ?? []) {
      const root = join(base, "@earendil-works/pi-ai");
      let manifest;
      try { manifest = JSON.parse(await readFile(join(root, "package.json"), "utf8")); } catch { continue; }
      if (manifest.exports?.["."]?.import !== "./dist/index.js") break;
      nativeModelFeatures = await import(pathToFileURL(join(root, "dist/index.js")).href);
      break;
    }
  } catch { /* Older Pi builds may only report reasoning for the current model through RPC. */ }

  // Pi 0.80.4 added `agent_settled`: the only event that says no automatic
  // retry, compaction retry or queued continuation remains. `agent_end` fires
  // once per low-level run and may be followed by another run, so it can end a
  // turn only on a runtime positively identified as older than 0.80.4.
  // settleMode: "settled" (version >= 0.80.4, or the first `agent_settled` was
  // seen), "legacy" (version known and older) or "unknown" (no package found,
  // for example a launcher or wrapper). An unknown runtime never completes on a
  // bare `agent_end`: it waits for `agent_settled` and otherwise for a quiet
  // runtime (see armSettleProbe). Detected here, before any work is admitted.
  let settleMode = "unknown";
  let piVersion;
  try {
    const { readFile } = await import("node:fs/promises");
    const { isAbsolute, dirname, resolve } = await import("node:path");
    const entry = config.runtimeArgs.find(value => typeof value === "string" && isAbsolute(value) && value.endsWith(".js"));
    const PACKAGE = "@earendil-works/pi-coding-agent";
    const candidates = [];
    // The script's own package, found by walking up from the entry script.
    for (let directory = entry ? dirname(entry) : undefined; directory;) {
      candidates.push(join(directory, "package.json"));
      const parent = dirname(directory);
      directory = parent === directory ? undefined : parent;
    }
    // A launcher (`pi`, `pi.cmd`) next to a global install: npm keeps the
    // package in `node_modules` beside it (Windows) or in `../lib/node_modules`.
    if (isAbsolute(config.runtimeProgram)) {
      const bin = dirname(config.runtimeProgram);
      candidates.push(
        join(bin, "node_modules", PACKAGE, "package.json"),
        resolve(bin, "..", "lib", "node_modules", PACKAGE, "package.json"),
      );
    }
    for (const candidate of candidates) {
      let manifest;
      try { manifest = JSON.parse(await readFile(candidate, "utf8")); } catch { continue; }
      if (manifest?.name !== PACKAGE) continue;
      const [major, minor, patch] = String(manifest.version).split(/[.+-]/).map(Number);
      if (![major, minor, patch].every(Number.isSafeInteger)) break;
      piVersion = [major, minor, patch];
      settleMode = (major > 0 || minor > 80 || (minor === 80 && patch >= 4)) ? "settled" : "legacy";
      break;
    }
  } catch { /* An unidentified Pi build uses the quiet-runtime fallback until it reports agent_settled. */ }

  // The private agent directory, the `nano` provider and `-e` after
  // `--no-extensions` were verified on Pi 1.4.0. A runtime positively older than
  // that is refused; an unidentified launcher is let through.
  if (nano && piVersion && (piVersion[0] < 1 || (piVersion[0] === 1 && piVersion[1] < 4))) {
    throw fail("unsupported-native-version", "Nano sessions need Pi 1.4.0 or newer.");
  }
  if (config.nativeSubagents === true) throw fail("unsupported-policy", "This Pi adapter cannot enforce native subagent policy.");
  if (config.coordination === true) throw fail("unsupported-policy", "This Pi RPC adapter cannot register the coordinator tool.");
  // The board is optional for ordinary Pi, so the chat
  // starts without it and the host shows that board tools are unavailable.
  if (Array.isArray(config.hostTools) && config.hostTools.includes("board")) emit({ type: "notice", code: "unsupported-board-tool" });
  if (config.permissionMode === "workspace-write") {
    throw fail("unsupported-policy", "This Pi adapter cannot enforce workspace-only writes as an OS boundary.");
  }
  const builtInTools = new Set(["read", "bash", "edit", "write", "grep", "find", "ls"]);
  const readOnlyTools = new Set(["read", "grep", "find", "ls"]);
  if (config.allowedTools !== undefined && (!Array.isArray(config.allowedTools)
    || config.allowedTools.some((name) => typeof name !== "string" || !builtInTools.has(name)))) {
    throw fail("unsupported-policy", "The Pi tool allowlist contains an unsupported tool name.");
  }
  const effectiveAllowedTools = Array.isArray(config.allowedTools)
    ? config.allowedTools.filter((name) => config.permissionMode !== "read-only" || readOnlyTools.has(name))
    : config.permissionMode === "read-only" ? [...readOnlyTools] : undefined;

  const catalogOnly = !nano && config.catalogOnly === true;
  // A host-private native branch (ADR-070, ADR-079). Pi copies its own session:
  // `--fork` for the whole chat, and for a cut before a user message the RPC
  // `fork` command on a process that has only opened the source. The source file
  // is read and never written by this adapter; the copy is Pi's own JSONL in the
  // new chat's private session directory.
  const fork = config.fork;
  const cut = fork?.beforeBlockId;
  if (fork !== undefined) {
    const shaped = typeof fork === "object" && fork !== null && !Array.isArray(fork);
    if (!shaped || Object.keys(fork).some((key) => !["nativeId", "nativePath", "beforeBlockId"].includes(key))
      || typeof fork.nativeId !== "string" || fork.nativeId.length < 1 || fork.nativeId.length > 200
      || (fork.nativePath !== undefined && (typeof fork.nativePath !== "string" || fork.nativePath.includes("\0") || !isAbsolutePath(fork.nativePath)))
      || (cut !== undefined && (typeof cut !== "string" || cut.length < 1 || cut.length > 256))
      || config.nativeId != null || config.nativePath != null || catalogOnly || config.coordination === true) {
      throw fail("invalid-session", "The Pi branch reference is invalid.");
    }
    // Pi names its source by file. Without one, or with the Nano lane's private
    // history, there is nothing to copy: the host falls back to a linked branch.
    if (nano || fork.nativePath === undefined || !await isMaterialized(fork.nativePath)) {
      throw fail("branch-unsupported", "This chat cannot be branched natively.");
    }
  }
  // A cut opens the source itself and branches over RPC, so every flag that could
  // write to it (a name, a model or reasoning change) waits until the copy exists.
  const cutFork = fork !== undefined && cut !== undefined;
  // Nano never passes `--approve`: project `.pi` resources stay untrusted.
  const bundledDir = nano ? join(config.nano.agentDir, "bundled") : undefined;
  const commandArgs = [
    ...(bundledDir ? ["--require", join(bundledDir, "relay-auth.cjs")] : []),
    ...config.runtimeArgs, "--mode", "rpc", ...(nano ? ["--no-approve", "--offline"] : ["--approve"]), "--session-dir", config.sessionDir,
  ];
  if (catalogOnly) {
    commandArgs.push("--no-session");
  } else {
    if (fork !== undefined) {
      if (cutFork) commandArgs.push("--session", fork.nativePath);
      else commandArgs.push("--fork", fork.nativePath, "--session-id", randomUUID());
    } else if (config.nativePath) commandArgs.push("--session", config.nativePath);
    else if (config.nativeId) commandArgs.push("--session-id", config.nativeId);
    if (config.title && !cutFork) commandArgs.push("--name", config.title);
  }
  // Pi 1.4.0 exits when `--provider` comes without `--model`, so a Nano start
  // without a model passes neither and lets Pi restore the session's model.
  if (cutFork) { /* The copy keeps the model and reasoning level of the history it inherits. */ }
  else if (nano) { if (config.model) commandArgs.push("--provider", nanoProvider, "--model", config.model.id); }
  else {
    if (config.model?.provider) commandArgs.push("--provider", config.model.provider);
    if (config.model?.id) commandArgs.push("--model", config.model.id);
    if (config.thinkingLevel) commandArgs.push("--thinking", config.thinkingLevel);
  }
  if (bundledDir) {
    const windows = process.platform === "win32";
    const windowsShell = "nano_powershell";
    const nativeTools = windows
      ? (effectiveAllowedTools ?? ["read", "edit", "write", "bash"]).map((name) => name === "bash" ? windowsShell : name)
      : effectiveAllowedTools;
    // Disable discovery and explicitly load only the host's bundled assets.
    if (Array.isArray(nativeTools)) {
      const selected = nanoSidekick ? [...nativeTools, "sidekick"] : nativeTools;
      if (selected.length === 0) commandArgs.push("--no-tools");
      else commandArgs.push("--tools", selected.join(","));
    }
    commandArgs.push("--no-skills", "--skill", join(bundledDir, "bes-deep-mode", "SKILL.md"));
    commandArgs.push("--no-extensions", "-e", join(bundledDir, "skill-paths.ts"));
    if (config.nano.guardExtension) commandArgs.push("-e", config.nano.guardExtension);
    if (nativeTools?.includes(windowsShell)) commandArgs.push("-e", join(bundledDir, "windows-powershell.ts"));
    if (nanoSidekick) commandArgs.push("-e", join(bundledDir, "nano-sidekick.ts"));
  } else if (Array.isArray(effectiveAllowedTools)) {
    if (effectiveAllowedTools.length === 0) commandArgs.push("--no-tools", "--no-extensions");
    else commandArgs.push("--tools", effectiveAllowedTools.join(","), "--no-extensions");
  }

  // Nano starts Pi from a cleared environment: an OS allowlist plus the Nano
  // variables. Nothing else is inherited, so no provider API key, token or
  // proxy credential of the user reaches the agent or its shell tools. The
  // allowlist is what a program started by a shell tool needs to run (system
  // directories, executable lookup, temp and profile locations, locale); it
  // holds no secrets. The preload consumes NANO_RELAY_KEY before Pi starts.
  // Proxy variables are left out on purpose: they can embed
  // credentials and the relay is on loopback.
  function nanoChildEnvironment(lane) {
    const windows = process.platform === "win32";
    const exact = new Set(windows ? [
      "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC", "PATHEXT", "PATH", "NODEFAULTCURRENTDIRECTORYINEXEPATH", "TEMP", "TMP", "USERPROFILE",
      "HOMEDRIVE", "HOMEPATH", "APPDATA", "LOCALAPPDATA", "PROGRAMDATA", "PROGRAMFILES", "PROGRAMFILES(X86)",
      "PROGRAMW6432", "COMMONPROGRAMFILES", "COMMONPROGRAMFILES(X86)", "COMMONPROGRAMW6432", "ALLUSERSPROFILE",
      "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE", "OS", "USERNAME", "USERDOMAIN", "COMPUTERNAME",
      "PSMODULEPATH", "LANG", "TZ", "TERM",
    ] : [
      "PATH", "HOME", "USER", "LOGNAME", "SHELL", "TMPDIR", "LANG", "TZ", "TERM", "XDG_RUNTIME_DIR",
      "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME",
    ]);
    const environment = {};
    for (const [name, value] of Object.entries(process.env)) {
      if (typeof value !== "string" || value.includes("\0")) continue;
      // Windows names are case-insensitive: `Path`, `PATH` and `SystemRoot` all match.
      const key = windows ? name.toUpperCase() : name;
      if (exact.has(key) || key.startsWith("LC_")) environment[name] = value;
    }
    return {
      ...environment,
      PI_CODING_AGENT_DIR: lane.agentDir,
      PI_OFFLINE: "1",
      PI_SKIP_VERSION_CHECK: "1",
      PI_TELEMETRY: "0",
      NANO_RELAY_KEY: nanoRelayKey,
      NANO_RELAY_PROVIDER: nanoProvider,
    };
  }

  let instructionDirectory;
  if (!catalogOnly && typeof config.instructions === "string" && config.instructions.trim()) {
    instructionDirectory = await mkdtemp(join(config.sessionDir, "instructions-"));
    const instructionPath = join(instructionDirectory, "append.md");
    await writeFile(instructionPath, config.instructions, { mode: 0o600 });
    commandArgs.push("--append-system-prompt", instructionPath);
  }
  // Read-only keeps to the read-only tool list, so it gets no session servers.
  // Their tools are declared directly, like built-in tools. Each server is
  // registered under its name plus a fresh random suffix: Pi lets a `mcp.json`
  // server of the same name win over a registered one, and no configuration
  // can name a server it cannot know. Blocks show the host's own name again,
  // `mcp__<name>__<tool>` with the name's `-` kept. Pi replaces `-` in MCP tool
  // names, so a dashed name such as `nano-computer-use` comes only from here.
  const sessionMcpPrefixes = new Map();
  if (!catalogOnly && pluginMcpServers.length && effectiveAllowedTools === undefined) {
    instructionDirectory ??= await mkdtemp(join(config.sessionDir, "instructions-"));
    const extensionPath = join(instructionDirectory, "session-mcp.ts");
    const suffix = randomUUID().replaceAll("-", "").slice(0, 16);
    const servers = pluginMcpServers.map(({ name, command, args }) => {
      const registered = `${name.replaceAll("-", "_")}_${suffix}`;
      sessionMcpPrefixes.set(`mcp__${registered}__`, `mcp__${name}__`);
      return { name: registered, command, args: [...args] };
    });
    await writeFile(extensionPath, sessionMcpExtension(servers), { mode: 0o600 });
    commandArgs.push("-e", extensionPath);
  }
  const child = spawn(config.runtimeProgram, commandArgs, {
    cwd: config.cwd,
    stdio: ["pipe", "pipe", "pipe"],
    windowsHide: true,
    shell: false,
    ...(nano ? { env: nanoChildEnvironment(config.nano) } : {}),
  });
  child.stderr.on("data", () => {});

  let closed = false;
  let disposing = false;
  let status = "starting";
  let state = {};
  let model;
  let availableModels = [];
  let requestSequence = 0;
  let blockSequence = 0;
  let stdoutBytes = Buffer.alloc(0);
  let admittedTurns = 0;
  let lastTurnOutcome;
  // The error of a failed assistant message is held until the turn settles:
  // Pi may still retry it, and the host pauses its composer queue on an error.
  let pendingTurnError;
  let settleTimer;
  let settleEpoch = 0;
  let streamTimestamp;
  let compactionId;
  const pending = new Map();
  const blocks = new Map();
  const approvals = new Map();
  const contentBlocks = new Map();

  const opaque = (prefix, value) => `${prefix}-${createHash("sha256").update(String(value)).digest("hex").slice(0, 24)}`;
  // Stable identity of an assistant answer (`pi-assistant-*`) or thinking block
  // (`pi-thinking-*`): the message timestamp plus the block's rank among blocks
  // of that kind in the message. Undefined when Pi gave no usable timestamp.
  const assistantBlockId = (kind, timestamp, rank) => (Number.isSafeInteger(timestamp) && timestamp > 0 ? opaque(`pi-${kind}`, `${timestamp}:${rank}`) : undefined);
  const setStatus = (next) => {
    if (status === next) return;
    status = next;
    emit({ type: "status", status: next });
  };
  const putBlock = (block) => {
    blocks.set(block.id, block);
    emit({ type: "block", block });
  };
  const updateBlock = (id, patch) => {
    const current = blocks.get(id);
    if (current) putBlock({ ...current, ...patch });
  };
  const safeToolName = (name) => {
    if (typeof name !== "string" || name.length > 160) return "tool";
    for (const [registered, shown] of sessionMcpPrefixes) {
      if (name.startsWith(registered)) return `${shown}${name.slice(registered.length)}`;
      // Any other tool spelled like it (an extension's own tool) is shown as Pi would name it.
      if (name.startsWith(shown)) return name.replaceAll("-", "_");
    }
    return name;
  };
  // Tool calls the model is writing, by block id, with the title last shown;
  // tool_execution_* takes them over.
  const preparingTools = new Map();
  const preparingCall = (event, message) => {
    const index = Number.isInteger(event.contentIndex) ? event.contentIndex : -1;
    const call = event.toolCall ?? event.partial?.content?.[index] ?? message?.content?.[index];
    // A call shown before its id arrives would become a second block once it does.
    if (call?.type !== "toolCall" || typeof call.id !== "string" || !call.id || typeof call.name !== "string" || !call.name) return;
    const id = opaque("pi-tool", call.id);
    const existing = blocks.get(id);
    if (existing && !preparingTools.has(id)) return;
    const toolName = safeToolName(call.name);
    const title = toolTitle(toolName, call.arguments);
    // Deltas arrive per token: the block changes only when its line does.
    if (existing && preparingTools.get(id) === title) return;
    preparingTools.set(id, title);
    putBlock({ ...(existing ?? { id, kind: "tool", label: toolName, toolName, collapsible: true }), status: "streaming", title });
  };

  // Chat files (CONTRACT.md, "File events"): files a tool wrote or read and
  // images a tool returned. Only the location or the bytes are forwarded as a
  // `file` event, never added to block text; the host validates and opens them.
  const FILE_EVENT_LIMIT = 200;
  const INLINE_FILE_LIMIT = 20 * 1024 * 1024;
  const INLINE_BASE64_LIMIT = Math.ceil(INLINE_FILE_LIMIT / 3) * 4;
  const IMAGE_EXTENSION_TYPES = { png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp" };
  const INLINE_MEDIA_TYPES = new Set([
    "image/png", "image/jpeg", "image/gif", "image/webp",
    "audio/wav", "audio/x-wav", "audio/mpeg", "audio/mp3", "audio/ogg", "audio/webm", "audio/mp4", "audio/aac", "audio/flac",
  ]);
  const notedFiles = new Set();
  const imageTypeOfPath = (value) => {
    const extension = String(value).split(".").pop().toLowerCase();
    return Object.hasOwn(IMAGE_EXTENSION_TYPES, extension) ? IMAGE_EXTENSION_TYPES[extension] : undefined;
  };
  const noteFile = (blockId, rawPath, origin) => {
    if (typeof rawPath !== "string" || notedFiles.size >= FILE_EVENT_LIMIT) return;
    const trimmed = rawPath.replace(/^@/, "").trim();
    if (!trimmed || trimmed.length > 4096 || trimmed.includes("\0")) return;
    const absolute = isAbsolutePath(trimmed) ? trimmed : resolvePath(config.cwd, trimmed);
    const key = `${blockId}\0${absolute}`;
    if (notedFiles.has(key)) return;
    notedFiles.add(key);
    const mimeType = imageTypeOfPath(absolute);
    emit({ type: "file", blockId, path: absolute, origin, ...(mimeType ? { mimeType } : {}) });
  };
  const noteInlineFile = (blockId, mimeType, data, origin) => {
    const type = typeof mimeType === "string" ? mimeType.toLowerCase() : "";
    if (!INLINE_MEDIA_TYPES.has(type) || typeof data !== "string" || !data || data.length > INLINE_BASE64_LIMIT
      || notedFiles.size >= FILE_EVENT_LIMIT || !/^[A-Za-z0-9+/]+={0,2}$/.test(data)) return;
    const key = `${blockId}\0inline:${data.length}:${data.slice(0, 48)}:${data.slice(-48)}`;
    if (notedFiles.has(key)) return;
    notedFiles.add(key);
    emit({ type: "file", blockId, origin, inline: { mimeType: type, base64: data } });
  };
  // A finished tool call: the file `write`/`edit` changed, the image file
  // `read` showed, or an image any other tool returned.
  const noteToolFiles = (blockId, toolName, path, result, isError) => {
    if (isError) return;
    if (toolName === "write" || toolName === "edit") { noteFile(blockId, path, "written"); return; }
    if (toolName === "read" && typeof path === "string" && imageTypeOfPath(path)) { noteFile(blockId, path, "read"); return; }
    for (const part of Array.isArray(result?.content) ? result.content : []) {
      if (part?.type === "image") noteInlineFile(blockId, part.mimeType, part.data, toolName === "read" ? "read" : "returned");
    }
  };
  const toolPaths = new Map();

  // Tool arguments and results are arbitrary native values. Blocks carry only a
  // one-line title and bounded output text, never the raw objects.
  const TOOL_TEXT_LIMIT = 16 * 1024;
  const isHighSurrogate = (code) => code >= 0xd800 && code <= 0xdbff;
  const isLowSurrogate = (code) => code >= 0xdc00 && code <= 0xdfff;
  // Cuts never split a surrogate pair: the host rejects lone surrogates.
  const headEnd = (text, end) => (isHighSurrogate(text.charCodeAt(end - 1)) ? end - 1 : end);
  const tailStart = (text, start) => (isLowSurrogate(text.charCodeAt(start)) ? start + 1 : start);
  const oneLine = (value, limit) => {
    // Only the head can be shown: a long value streamed per token is not re-scanned whole,
    // and a surrogate pair split by the stream never reaches a frame half-made.
    const text = String(value);
    const head = text.length > limit * 4 ? text.slice(0, headEnd(text, limit * 4)) : text;
    const line = (head.toWellFormed?.() ?? head).replace(/\s+/g, " ").trim();
    return line.length <= limit ? line : `${line.slice(0, headEnd(line, limit - 1))}…`;
  };
  const boundToolText = (value) => {
    const text = value.toWellFormed?.() ?? value;
    if (text.length <= TOOL_TEXT_LIMIT) return { text, truncated: false };
    const half = Math.floor(TOOL_TEXT_LIMIT / 2);
    const head = headEnd(text, half);
    const tail = tailStart(text, text.length - half);
    const marker = `\n… ${tail - head} characters omitted …\n`;
    return { text: `${text.slice(0, head)}${marker}${text.slice(tail)}`, truncated: true };
  };
  const compactArgs = (args) => Object.entries(args).slice(0, 8).map(([key, value]) => {
    if (typeof value === "string") return `${key}: ${oneLine(value, 60)}`;
    if (["number", "boolean"].includes(typeof value) || value === null) return `${key}: ${value}`;
    return `${key}: ${Array.isArray(value) ? "[…]" : "{…}"}`;
  }).join(", ");
  // Pi's subagent tool (single `agent`/`task`, parallel `tasks`, sequential
  // `chain`): the line names who was called and what they were asked, not the
  // argument keys.
  const delegationDetail = (input, text) => {
    const single = (entry) => [text(entry?.agent), text(entry?.task)].filter(Boolean).join(" — ");
    const many = Array.isArray(input.tasks) ? input.tasks : Array.isArray(input.chain) ? input.chain : undefined;
    if (!many) return single(input) || compactArgs(input);
    const pairs = many.map(single).filter(Boolean);
    return pairs.length ? pairs.join(Array.isArray(input.tasks) ? "; " : " → ") : compactArgs(input);
  };
  const toolTitle = (toolName, args) => {
    const input = args && typeof args === "object" && !Array.isArray(args) ? args : {};
    const text = (value) => (typeof value === "string" && value.trim() ? value : "");
    let detail;
    if (["bash", "powershell", "nano_powershell"].includes(toolName)) detail = text(input.command);
    else if (["read", "edit", "write", "ls"].includes(toolName)) detail = text(input.path);
    else if (toolName === "grep" || toolName === "find") {
      detail = [text(input.pattern), text(input.path)].filter(Boolean).join(" in ");
    } else if (toolName === "subagent") detail = delegationDetail(input, text);
    else detail = compactArgs(input);
    return oneLine(detail ? `${toolName}: ${detail}` : toolName, 200);
  };
  const toolResultText = (result) => {
    const parts = Array.isArray(result?.content) ? result.content : [];
    return parts.map((part) => {
      if (part?.type === "text" && typeof part.text === "string") return part.text;
      return part?.type === "image" ? "[image]" : "[unsupported content]";
    }).join("\n");
  };

  // Completes the in-flight compaction block. Native end events are
  // authoritative; turn settlement and the compact response are fallbacks.
  const finishCompaction = (nextStatus, safeSummary) => {
    if (!compactionId) return;
    updateBlock(compactionId, { status: nextStatus, safeSummary });
    compactionId = undefined;
  };
  // The native summary and error text stay private; only the outcome is shown.
  const compactionOutcome = (frame) => {
    if (frame.aborted === true) return { status: "interrupted", summary: "Context compaction was cancelled." };
    if (frame.result) return { status: "complete", summary: "Context was compacted." };
    return { status: "failed", summary: "Context compaction failed." };
  };

  const writeNative = (value, callback) => {
    if (closed || !child.stdin.writable) throw fail("not-running", "The Pi runtime is not running.");
    child.stdin.write(`${JSON.stringify(value)}\n`, callback);
  };
  const request = (type, extra = {}) => new Promise((resolve, reject) => {
    const id = `piui-native-${++requestSequence}`;
    pending.set(id, { type, resolve, reject });
    try { writeNative({ id, type, ...extra }); }
    catch (error) { pending.delete(id); reject(error); }
  });

  const textOf = (message) => {
    if (typeof message?.content === "string") return message.content;
    if (!Array.isArray(message?.content)) return "";
    return message.content.filter((part) => part?.type === "text" && typeof part.text === "string").map((part) => part.text).join("");
  };
  // A user message lists each image it carried as an `[image]` line after
  // its text; image bytes never reach a block.
  const userText = (message) => {
    const images = Array.isArray(message?.content) ? message.content.filter((part) => part?.type === "image").length : 0;
    const text = textOf(message);
    if (!images) return text;
    const markers = Array.from({ length: images }, () => "[image]").join("\n");
    return text ? `${text}\n\n${markers}` : markers;
  };
  // The live event has no session-entry id. Pi saves the native message
  // identity with the entry, so a fresh branch can resolve the live block.
  const liveUserId = (message) => {
    if (typeof message.id === "string" && message.id) return opaque("pi-message", message.id);
    if (Number.isSafeInteger(message.timestamp) && message.timestamp > 0) {
      return opaque("pi-user", JSON.stringify([message.timestamp, userText(message)]));
    }
    return undefined;
  };
  // Native image input (Pi RPC `images`: ImageContent). Only a model that
  // declares image input receives them; nothing is ever dropped silently.
  const IMAGE_TYPES = new Set(["image/png", "image/jpeg", "image/gif", "image/webp"]);
  const promptImages = (images) => {
    if (images === undefined || images === null) return [];
    if (!Array.isArray(images) || images.length > 6 || images.some((image) => !image || typeof image !== "object"
      || !IMAGE_TYPES.has(image.mimeType) || typeof image.data !== "string" || !image.data)) {
      throw fail("invalid-request", "The prompt images are invalid.");
    }
    return images.map((image) => ({ type: "image", data: image.data, mimeType: image.mimeType }));
  };
  const acceptsImages = (nativeModel) => Array.isArray(nativeModel?.input) && nativeModel.input.includes("image");
  const mapModel = (candidate) => candidate && typeof candidate.id === "string" ? {
    id: candidate.id,
    ...(typeof candidate.provider === "string" ? { provider: candidate.provider } : {}),
    name: typeof candidate.name === "string" ? candidate.name : candidate.id,
    // Nano models have no thinking levels in v1, whatever Pi infers for them.
    ...(nano ? {} : nativeModelFeatures?.getSupportedThinkingLevels ? { thinkingLevels: nativeModelFeatures.getSupportedThinkingLevels(candidate) } : Array.isArray(candidate.thinkingLevels) ? { thinkingLevels: candidate.thinkingLevels.filter((x) => typeof x === "string") } : {}),
  } : undefined;
  // A Nano session lists only Nano models, never another provider's.
  const mapModels = (list) => (Array.isArray(list) ? list : []).map(mapModel).filter((entry) => entry && (!nano || entry.provider === nanoProvider));
  // The messages of the branch Pi is on: `leafId` names the tip and every
  // entry names its parent, so an abandoned branch never shows up linearly.
  // An older Pi that reports no leaf (or an unknown one) keeps the file order.
  const activeBranch = (entries, leafId) => {
    if (leafId === undefined) return entries;
    if (leafId === null) return [];
    const byId = new Map();
    for (const entry of entries) if (typeof entry?.id === "string") byId.set(entry.id, entry);
    let cursor = byId.get(leafId);
    if (!cursor) return entries;
    const path = [];
    const seen = new Set();
    while (cursor && !seen.has(cursor.id)) {
      seen.add(cursor.id);
      path.push(cursor);
      cursor = typeof cursor.parentId === "string" ? byId.get(cursor.parentId) : undefined;
    }
    return path.reverse();
  };
  // Projects the session entries of the active branch to the blocks the stream
  // produces: user messages, one block per text and thinking content block (the
  // same ids as live), one tool block per call with its result linked by
  // `toolCallId`, and compactions. `running` is a turn still in flight.
  const historyBlocks = (entries, leafId, running) => {
    const branch = activeBranch(Array.isArray(entries) ? entries : [], leafId);
    const result = [];
    const taken = new Set();
    const toolAt = new Map();
    const unique = (preferred, fallback) => {
      const id = preferred && !taken.has(preferred) ? preferred : fallback;
      taken.add(id);
      return id;
    };
    const lastAssistant = branch.findLastIndex((entry) => entry?.type === "message" && entry.message?.role === "assistant");
    branch.forEach((entry, position) => {
      const createdAt = typeof entry?.timestamp === "string" ? { createdAt: entry.timestamp } : {};
      const entryKey = entry?.id ?? `entry-${++blockSequence}`;
      if (entry?.type === "compaction") {
        result.push({ id: unique(undefined, opaque("pi-entry", entryKey)), kind: "compaction", label: "Compaction", status: "complete", safeSummary: "Context was compacted.", ...createdAt });
        return;
      }
      if (entry?.type !== "message" || !entry.message) return;
      const message = entry.message;
      if (message.role === "user") {
        result.push({ id: unique(undefined, opaque("pi-entry", entryKey)), kind: "user", label: "You", status: "complete", text: userText(message), ...createdAt });
      } else if (message.role === "toolResult" && typeof message.toolCallId === "string") {
        const at = toolAt.get(message.toolCallId);
        if (at === undefined) return;
        const output = boundToolText(toolResultText(message));
        const call = result[at.index];
        result[at.index] = {
          ...call, status: message.isError === true ? "failed" : "complete", text: output.text, truncated: output.truncated,
          safeSummary: message.isError === true ? "The tool failed." : "The tool completed.",
        };
        noteToolFiles(call.id, call.toolName, at.path, message, message.isError === true);
      } else if (message.role === "assistant" && Array.isArray(message.content)) {
        // Pi allocates the entry id after `message_end`, so live events never
        // carry it; the message `timestamp` names the same answer in both.
        const stopped = message.stopReason === "aborted" ? "interrupted" : message.stopReason === "error" ? "failed" : "complete";
        let textRank = 0;
        let thinkingRank = 0;
        // Tools run after the message ends, so live their blocks follow all of its text.
        const calls = [];
        for (const part of message.content) {
          if (part?.type === "text" || part?.type === "thinking") {
            const kind = part.type === "text" ? "assistant" : "thinking";
            // Every part takes a rank, shown or not, as the stream's content blocks do.
            const rank = kind === "assistant" ? textRank++ : thinkingRank++;
            const text = kind === "assistant" ? part.text : part.thinking;
            if (typeof text !== "string" || !text.trim()) continue;
            const id = unique(assistantBlockId(kind, message.timestamp, rank), opaque("pi-entry", `${entryKey}:${kind}:${rank}`));
            result.push({ id, kind, label: kind === "thinking" ? "Thinking" : "Pi", status: stopped, text, ...createdAt });
          } else if (part?.type === "toolCall" && typeof part.id === "string") {
            const name = safeToolName(part.name);
            const args = part.arguments && typeof part.arguments === "object" && !Array.isArray(part.arguments) ? part.arguments : {};
            // A call without a recorded result never finished, unless its turn is still running.
            const status = running && position === lastAssistant ? "streaming" : "interrupted";
            calls.push({
              path: typeof args.path === "string" ? args.path : undefined, callId: part.id,
              block: { id: unique(opaque("pi-tool", part.id), opaque("pi-entry", `${entryKey}:tool:${part.id}`)), kind: "tool", label: name, toolName: name, collapsible: true, status, title: toolTitle(name, args), ...createdAt },
            });
          }
        }
        for (const call of calls) {
          toolAt.set(call.callId, { index: result.length, path: call.path });
          result.push(call.block);
        }
      }
    });
    return result;
  };

  // Select values stay adapter-private. The host sees opaque option ids with
  // bounded one-line labels and answers with an id (or label) in `text`.
  const MAX_SELECT_OPTIONS = 200;
  const selectChoices = (values) => values.slice(0, MAX_SELECT_OPTIONS).map((value, index) => ({
    id: `option-${index + 1}`,
    label: oneLine(value, 200) || `Option ${index + 1}`,
    value,
  }));

  // Fire-and-forget extension UI expects no reply. Only known presentation
  // fields are forwarded; the host bounds, sanitizes and projects them to an
  // ephemeral surface event. Oversized values are dropped here so a frame
  // stays small; the host then reports the request as unsupported.
  const SURFACE_METHODS = new Set(["notify", "setStatus", "setWidget", "setTitle", "set_editor_text"]);
  const SURFACE_TEXT_FIELDS = ["message", "notifyType", "statusKey", "statusText", "widgetKey", "widgetPlacement", "title", "text"];
  const MAX_SURFACE_TEXT = 128 * 1024;
  const MAX_SURFACE_LINES = 101;
  const surfaceRequest = (frame) => {
    const request = { method: typeof frame.method === "string" ? frame.method.slice(0, 64) : "unsupported" };
    if (typeof frame.id === "string" && frame.id.length <= 256) request.id = frame.id;
    if (!SURFACE_METHODS.has(request.method)) return request;
    for (const field of SURFACE_TEXT_FIELDS) {
      const value = frame[field];
      if (value === null || (typeof value === "string" && value.length <= MAX_SURFACE_TEXT)) request[field] = value;
    }
    if (frame.widgetLines === null) request.widgetLines = null;
    else if (Array.isArray(frame.widgetLines) && frame.widgetLines.length <= MAX_SURFACE_LINES
      && frame.widgetLines.every((line) => typeof line === "string" && line.length <= MAX_SURFACE_TEXT)) {
      request.widgetLines = frame.widgetLines;
    }
    return request;
  };
  // Pi resolves a timed dialog itself; its approval then retires here too.
  const MAX_DIALOG_TIMEOUT_MS = 24 * 60 * 60 * 1000;
  const retireApproval = (id) => {
    const item = approvals.get(id);
    if (!item) return;
    if (item.timer) clearTimeout(item.timer);
    approvals.delete(id);
    emit({ type: "approvalResolved", requestId: id });
  };

  // This input namespace belongs to the explicitly loaded extension. Native
  // tool-start supplies the validated operation; the dialog title carries only
  // the tool call ID. No person-facing approval or assistant text enters here.
  const sidekickInput = "piui-nano-sidekick.v1:";
  const nanoSidekickCalls = new Map();
  const clearNanoSidekickCalls = () => {
    for (const call of nanoSidekickCalls.values()) call.controller.abort();
    nanoSidekickCalls.clear();
  };
  const handleSidekickInput = (frame) => {
    if (typeof frame.title !== "string" || !frame.title.startsWith(sidekickInput)) return false;
    if (typeof frame.id !== "string") return true;
    const toolCallId = frame.title.slice(sidekickInput.length);
    const call = nanoSidekickCalls.get(toolCallId);
    const respond = (reply, callback) => writeNative({ type: "extension_ui_response", id: frame.id, ...reply }, callback);
    if (frame.method !== "input" || !call || call.used) {
      respond({ cancelled: true });
      return true;
    }
    call.used = true;
    const { signal } = call.controller;
    const unknownDelivery = () => fail("native-outcome-unknown", "Nano may have received the sidekick result. Check the lead conversation before retrying.");
    const deliver = (result) => new Promise((resolve, reject) => {
      if (signal.aborted) return reject(signal.reason);
      const receipt = randomUUID();
      call.delivery = { receipt, resolve };
      respond({ value: JSON.stringify({ receipt, result }) }, (error) => { if (error) reject(unknownDelivery()); });
      // Once the input is on the pipe, only a matching tool result proves what
      // happened. Even an interrupt can race a result Pi has already accepted.
      signal.addEventListener("abort", () => reject(unknownDelivery()), { once: true });
    });
    void sidekickRequest(call.operation, { toolCallId, signal, deliver, unknownOnDeliveryTimeout: true }).catch((error) => {
      if (signal.aborted || call.delivery) return;
      try { respond({ value: JSON.stringify({ result: { ok: false, error: error.safeMessage ?? "The sidekick call failed." } }) }); }
      catch { /* The native process closed while handling this call. */ }
    });
    return true;
  };

  const handleExtensionRequest = (frame) => {
    if (nano && handleSidekickInput(frame)) return;
    if (!["select", "confirm", "input", "editor"].includes(frame.method) || typeof frame.id !== "string") {
      const known = SURFACE_METHODS.has(frame.method);
      // Unknown methods may wait for an answer; cancel them so the extension continues.
      if (!known && typeof frame.id === "string") writeNative({ type: "extension_ui_response", id: frame.id, cancelled: true });
      emit({ type: "extensionUi", request: surfaceRequest(frame) });
      return;
    }
    const id = `pi-approval-${++blockSequence}`;
    const offered = frame.method === "select" && Array.isArray(frame.options)
      ? frame.options.filter((value) => typeof value === "string")
      : [];
    const choices = frame.method === "select" ? selectChoices(offered) : undefined;
    let description = typeof frame.message === "string" ? frame.message : "Pi needs a response to continue.";
    if (offered.length > MAX_SELECT_OPTIONS) {
      description = `${description} Only the first ${MAX_SELECT_OPTIONS} options can be chosen here.`;
    }
    let decisions = ["approve-once", "cancel"];
    if (frame.method === "confirm") decisions = ["approve-once", "deny", "cancel"];
    else if (choices?.length === 0) decisions = ["cancel"];
    const timeoutMs = Number.isSafeInteger(frame.timeout) && frame.timeout > 0 && frame.timeout <= MAX_DIALOG_TIMEOUT_MS
      ? frame.timeout
      : undefined;
    const approval = {
      id,
      kind: frame.method === "confirm" ? "permission" : "input",
      title: typeof frame.title === "string" ? frame.title : "Pi request",
      description,
      decisions,
      ...(frame.method === "input" || frame.method === "editor" ? { inputLabel: frame.placeholder ?? "Response" } : {}),
      ...(choices ? { options: choices.map((choice) => ({ id: choice.id, label: choice.label })) } : {}),
      ...(frame.method === "editor" && typeof frame.prefill === "string" && frame.prefill.length <= MAX_SURFACE_TEXT
        ? { prefill: frame.prefill }
        : {}),
      ...(timeoutMs ? { timeoutMs } : {}),
    };
    const item = { nativeId: frame.id, method: frame.method, approval, choices };
    if (timeoutMs) {
      item.timer = setTimeout(() => retireApproval(id), timeoutMs);
      item.timer.unref?.();
    }
    approvals.set(id, item);
    emit({ type: "approval", approval });
  };

  // Builds the native reply before the request is retired, so an invalid
  // answer is rejected and the dialog stays answerable.
  const extensionResponse = (item, decision, text) => {
    const id = item.nativeId;
    if (decision === "cancel") return { type: "extension_ui_response", id, cancelled: true };
    if (item.method === "confirm") return { type: "extension_ui_response", id, confirmed: decision === "approve-once" };
    if (item.method === "select") {
      const choice = item.choices.find((option) => option.id === text)
        ?? item.choices.find((option) => option.label === text || option.value === text);
      if (!choice) throw fail("invalid-response", "Choose one of the offered options.");
      return { type: "extension_ui_response", id, value: choice.value };
    }
    if (typeof text === "string") return { type: "extension_ui_response", id, value: text };
    throw fail("invalid-response", "This approval response requires text.");
  };

  // The local Nano relay answers Pi in OpenAI shape with a `nano_*` code, and
  // Pi puts that text into the assistant message's `errorMessage`. The host
  // event has no code field (`error` carries only a message), so each code
  // becomes one fixed, localizable summary and the native text stays private.
  const NANO_RELAY_ERRORS = [
    ["nano_sign_in_required", "Sign in to Nano to continue."],
    ["nano_credits_exhausted", "Your Nano credits are used up."],
    ["nano_mode_locked", "This Nano mode is not available on your plan."],
    ["nano_rate_limited", "Nano is receiving too many requests. Try again shortly."],
    ["nano_offline", "Nano cannot be reached. Check your connection."],
    ["nano_client_too_old", "This version of Nano Desktop is too old. Update to continue."],
    ["nano_request_too_large", "The request is too large for Nano. Shorten the conversation or attachments."],
    ["nano_upstream_error", "The Nano model provider is unavailable. Try again shortly."],
  ];
  const classifyTurnError = (message) => {
    // Bounded first: the patterns below scan the text more than once.
    const detail = typeof message?.errorMessage === "string" ? message.errorMessage.slice(0, 2000).toLowerCase() : "";
    if (nano) {
      const relay = NANO_RELAY_ERRORS.find(([code]) => detail.includes(code));
      if (relay) return relay[1];
    }
    // A provider's own code outranks its status line: a 403 that says model_not_found is a model problem.
    if (/model[ _-]?not[ _-]?found/.test(detail)) return "The selected Pi model is unavailable.";
    if (/api[ _-]?key|authenticat|unauthori[sz]ed|forbidden|credential|log[ -]?in|\b401\b|\b403\b/.test(detail)) {
      return "The Pi runtime could not authenticate the selected model.";
    }
    if (/unsupported (parameter|value)|not supported (with|for) this model/.test(detail)) {
      return "The selected Pi model rejected the request settings.";
    }
    if (/model[ _-]?not[ _-]?found|model[^\n]*(not found|unknown|unavailable|does not exist|not have access|no access|not supported when)|unsupported[^\n]*model|\b404\b/.test(detail)) {
      return "The selected Pi model is unavailable.";
    }
    if (/context[ _-]?length|context window|maximum context|prompt is too long|too many tokens|request too large/.test(detail)) {
      return "The request is too long for the selected Pi model.";
    }
    if (detail.includes("subscription_sharing_workplace_individual_usage_limit_exceeded")) {
      return "Your ChatGPT workspace usage limit was reached. Open Nano account settings to manage ChatGPT usage.";
    }
    if (detail.includes("subscription_sharing_usage_limit_exceeded")) {
      return "Your ChatGPT plan usage limit was reached. Open Nano account settings to manage ChatGPT usage.";
    }
    // Not temporary: the account itself has nothing left to spend. Only an explicit signal says so
    // (a bare "billing" also appears in "billing service timed out").
    if (/insufficient[ _-]?quota|exceeded your current quota|credit balance|out of credits|no credits|billing[ _-]hard[ _-]limit/.test(detail)) {
      return "The model provider reports no credits or quota left on this account.";
    }
    if (/rate[ _-]?limit|quota|too many requests|\b429\b|overloaded|capacity/.test(detail)) {
      return "The Pi model provider is temporarily unavailable.";
    }
    // Native Node/OpenSSL codes use underscores (ERR_TLS_*, CERT_HAS_EXPIRED).
    // Normalize their separators once for the connection classes below.
    const transport = detail.replaceAll("_", " ");
    if (/enotfound|eai again|\bdns\b|getaddrinfo/.test(transport)) return "The Pi provider address could not be resolved.";
    if (/\btls\b|certificate|\bcert\b|unable to verify leaf signature/.test(transport)) return "The secure connection to the Pi provider failed.";
    if (/etimedout|timed? out|timeout/.test(detail)) return "The Pi provider request timed out.";
    if (/econnrefused|connection refused/.test(detail)) return "The Pi provider refused the connection.";
    if (/network|fetch failed|connection|econn|socket/.test(detail)) {
      return "The Pi runtime could not reach the model provider.";
    }
    return "The Pi turn failed.";
  };

  const settleTurn = () => {
    const outcome = lastTurnOutcome;
    const failure = pendingTurnError;
    lastTurnOutcome = undefined;
    pendingTurnError = undefined;
    // A failure Pi retried successfully never reaches the host as an error.
    if (outcome === "failed" && failure) emit({ type: "error", message: failure });
    if (admittedTurns > 0) {
      admittedTurns -= 1;
      if (outcome) emit({ type: "turnCompleted", outcome });
    }
  };

  // Fallback for a runtime of unknown version, which may never send
  // `agent_settled`: after `agent_end(willRetry:false)` the turn completes only
  // once the runtime stays quiet for SETTLE_GRACE_MS (no `agent_start`,
  // compaction or retry event) and `get_state` reports it neither streaming,
  // compacting nor holding queued messages. A busy probe re-arms the timer.
  const SETTLE_GRACE_MS = 250;
  const clearSettleTimer = () => {
    settleEpoch += 1;
    if (settleTimer) clearTimeout(settleTimer);
    settleTimer = undefined;
  };
  const completeSettled = () => {
    clearSettleTimer();
    clearNanoSidekickCalls();
    // A call that was written but never ran does not stay "running" after the turn.
    for (const id of preparingTools.keys()) updateBlock(id, { status: "interrupted" });
    preparingTools.clear();
    finishCompaction("complete", "Context compaction ended.");
    settleTurn();
    setStatus("idle");
  };
  const armSettleProbe = () => {
    clearSettleTimer();
    const epoch = settleEpoch;
    settleTimer = setTimeout(async () => {
      settleTimer = undefined;
      if (closed || settleMode !== "unknown") return;
      let busy = false;
      try {
        const latest = await request("get_state");
        busy = latest?.isStreaming === true || latest?.isCompacting === true
          || (Number.isSafeInteger(latest?.pendingMessageCount) && latest.pendingMessageCount > 0);
      } catch { busy = false; }
      if (closed || epoch !== settleEpoch || settleMode !== "unknown") return;
      if (busy) armSettleProbe();
      else completeSettled();
    }, SETTLE_GRACE_MS);
    settleTimer.unref?.();
  };

  // Pi is not version-pinned, so a newer Pi can emit event types this adapter
  // has never seen. Those the adapter knowingly does not show stay silent; any
  // other type gets one generic fallback block named by its type, never its
  // payload, so the session stays readable instead of dropping it unseen.
  const IGNORED_EVENTS = new Set([
    "turn_start", "turn_end", "queue_update", "auto_retry_start", "auto_retry_end", "extension_error",
  ]);
  const unknownEventTypes = new Set();
  const reportUnknownEvent = (type) => {
    const name = typeof type === "string" && /^[A-Za-z0-9_.:/-]{1,80}$/.test(type) ? type : "unknown";
    if (unknownEventTypes.has(name) || unknownEventTypes.size >= 64) return;
    unknownEventTypes.add(name);
    putBlock({
      id: `pi-unknown-${++blockSequence}`, kind: "unknown", label: "Pi event", status: "complete",
      safeSummary: `Unsupported Pi event: ${name}`, fallback: true,
    });
  };

  const handleNativeEvent = (frame) => {
    switch (frame.type) {
      case "agent_start":
        clearSettleTimer();
        lastTurnOutcome = undefined;
        pendingTurnError = undefined;
        setStatus("running");
        break;
      case "auto_retry_start": clearSettleTimer(); break;
      case "agent_end":
        // A run that Pi will retry is not the end of the turn; its outcome
        // stays pending until a later run ends. With the settle barrier,
        // agent_settled alone completes the turn.
        if (settleMode === "settled" || frame.willRetry === true) break;
        if (settleMode === "legacy") completeSettled();
        else armSettleProbe();
        break;
      case "agent_settled":
        settleMode = "settled";
        completeSettled();
        break;
      case "message_start": {
        if (frame.message?.role === "user") {
          const id = liveUserId(frame.message) ?? opaque("pi-message", `user-${++blockSequence}`);
          putBlock({ id, kind: "user", label: "You", status: "complete", text: userText(frame.message) });
        } else if (frame.message?.role === "assistant") streamTimestamp = frame.message.timestamp;
        break;
      }
      case "message_update": {
        const event = frame.assistantMessageEvent;
        if (!event || typeof event.type !== "string") break;
        // Pi's AssistantMessageEvent: `start`, `text_*`, `thinking_*`,
        // `toolcall_*`, `done`, `error`. Each family is routed explicitly, so a
        // tool call's streamed JSON arguments never become assistant prose.
        const phase = /^(text|thinking|toolcall)_(start|delta|end)$/.exec(event.type);
        if (!phase) {
          // `start` and `done` carry no content; message_end settles the blocks.
          if (event.type === "start" || event.type === "done") break;
          if (event.type === "error") {
            for (const id of contentBlocks.values()) {
              if (blocks.get(id)?.status === "streaming") updateBlock(id, { status: "failed", safeSummary: "The assistant turn ended with an error." });
            }
            break;
          }
          reportUnknownEvent(`message_update.${event.type}`);
          break;
        }
        // A call the model is still writing (a long file, a long command) is
        // shown at once as a running tool with its name and what is known of
        // its arguments, so the feed says what the agent is doing instead of
        // only "thinking". The streamed JSON never becomes prose; the block is
        // the one tool_execution_* continues (same call id).
        if (phase[1] === "toolcall") {
          preparingCall(event, frame.message);
          break;
        }
        const index = Number.isInteger(event.contentIndex) ? event.contentIndex : 0;
        const kind = phase[1] === "thinking" ? "thinking" : "assistant";
        const key = `${kind}:${index}`;
        let id = contentBlocks.get(key);
        if (!id) {
          const rank = [...contentBlocks.keys()].filter((existing) => existing.startsWith(`${kind}:`)).length;
          const stamp = Number.isSafeInteger(frame.message?.timestamp) ? frame.message.timestamp : streamTimestamp;
          id = assistantBlockId(kind, stamp, rank);
          if (!id || blocks.has(id)) id = `pi-stream-${++blockSequence}`;
          contentBlocks.set(key, id);
          putBlock({ id, kind, label: kind === "thinking" ? "Thinking" : "Pi", status: "streaming", text: "" });
        }
        if (phase[2] === "delta" && typeof event.delta === "string") {
          const current = blocks.get(id);
          if (current) current.text = `${current.text ?? ""}${event.delta}`;
          emit({ type: "textDelta", blockId: id, text: event.delta });
        } else if (phase[2] === "end") {
          // `*_end` carries the authoritative content; a dropped delta heals here.
          const current = blocks.get(id);
          const authoritative = typeof event.content === "string" && current && (current.text ?? "") !== event.content;
          updateBlock(id, { status: "complete", ...(authoritative ? { text: event.content } : {}) });
        }
        break;
      }
      case "message_end": {
        if (frame.message?.role === "assistant" && frame.message.usage) {
          const native = frame.message.usage;
          const usage = { id: createHash("sha256").update(JSON.stringify(frame.message)).digest("hex") };
          for (const [source, target] of [["input","inputTokens"],["output","outputTokens"],["cacheRead","cacheReadTokens"],["cacheWrite","cacheWriteTokens"],["totalTokens","totalTokens"]]) {
            if (Number.isSafeInteger(native[source]) && native[source] >= 0) usage[target] = native[source];
          }
          emit({ type: "usage", usage });
        }

        if (frame.message?.role === "assistant") {
          const interrupted = frame.message.stopReason === "aborted";
          // A call written in a message that failed or was stopped never runs.
          if (interrupted || frame.message.stopReason === "error") {
            for (const id of preparingTools.keys()) updateBlock(id, { status: interrupted ? "interrupted" : "failed" });
            preparingTools.clear();
          }
          const failed = frame.message.stopReason === "error";
          lastTurnOutcome = interrupted ? "interrupted" : failed ? "failed" : "succeeded";
          // Held until settlement: Pi may retry a transient failure.
          pendingTurnError = failed ? classifyTurnError(frame.message) : undefined;
          for (const id of contentBlocks.values()) updateBlock(id, { status: interrupted ? "interrupted" : failed ? "failed" : "complete" });
          contentBlocks.clear();
          streamTimestamp = undefined;
        }
        break;
      }
      case "tool_execution_start": case "tool_execution_update": case "tool_execution_end": {
        if (typeof frame.toolCallId !== "string") break;
        const id = opaque("pi-tool", frame.toolCallId);
        const existing = blocks.get(id);
        // The execution names the tool; a streamed call may have shown a partial name.
        const toolName = typeof frame.toolName === "string" && frame.toolName ? safeToolName(frame.toolName) : existing?.toolName ?? "tool";
        const ended = frame.type === "tool_execution_end";
        if (nanoSidekick && frame.toolName === "sidekick") {
          const call = nanoSidekickCalls.get(frame.toolCallId);
          if (frame.type === "tool_execution_start" && !call && admittedTurns > 0
            && frame.toolCallId.length > 0 && frame.toolCallId.length <= 128) {
            nanoSidekickCalls.set(frame.toolCallId, { operation: frame.args, controller: new AbortController(), used: false });
          }
          if (ended && call) {
            if (call.delivery && frame.isError === false && frame.result?.details?.nanoSidekickReceipt === call.delivery.receipt) {
              call.delivery.resolve();
            }
            call.controller.abort();
            nanoSidekickCalls.delete(frame.toolCallId);
          }
        }
        preparingTools.delete(id);
        // Updates carry the accumulated partial result, so each replaces the text.
        const result = ended ? frame.result : frame.partialResult;
        const output = result === undefined ? undefined : boundToolText(toolResultText(result));
        putBlock({
          ...(existing ?? { id, kind: "tool", label: toolName, toolName, collapsible: true }),
          status: ended ? (frame.isError ? "failed" : "complete") : "streaming",
          ...(frame.args !== undefined ? { title: toolTitle(toolName, frame.args) } : {}),
          ...(output ? { text: output.text, truncated: output.truncated } : {}),
          ...(ended ? { safeSummary: frame.isError ? "The tool failed." : "The tool completed." } : {}),
        });
        if (typeof frame.args?.path === "string" && toolPaths.size < 256) toolPaths.set(frame.toolCallId, frame.args.path);
        if (ended) {
          noteToolFiles(id, toolName, toolPaths.get(frame.toolCallId), frame.result, frame.isError === true);
          toolPaths.delete(frame.toolCallId);
        }
        break;
      }
      // Older Pi builds report automatic compaction with the auto_ prefix.
      case "compaction_start": case "auto_compaction_start":
        clearSettleTimer();
        finishCompaction("complete", "Context compaction ended.");
        compactionId = `pi-compaction-${++blockSequence}`;
        putBlock({
          id: compactionId, kind: "compaction", label: "Compaction", status: "streaming",
          safeSummary: "Context is being compacted.",
        });
        break;
      case "compaction_end": case "auto_compaction_end": {
        const outcome = compactionOutcome(frame);
        if (compactionId) finishCompaction(outcome.status, outcome.summary);
        else if (outcome.status === "failed") {
          // Overflow recovery can report a failure without a matching start.
          putBlock({
            id: `pi-compaction-${++blockSequence}`, kind: "compaction", label: "Compaction",
            status: "failed", safeSummary: outcome.summary,
          });
        }
        break;
      }
      case "extension_ui_request": handleExtensionRequest(frame); break;
      case "session_info_changed": if (typeof frame.name === "string") state.sessionName = frame.name; break;
      case "thinking_level_changed": state.thinkingLevel = frame.level; break;
      default:
        if (!IGNORED_EVENTS.has(frame.type)) reportUnknownEvent(frame.type);
    }
  };

  const failNative = () => {
    if (closed) return;
    closed = true;
    clearSettleTimer();
    clearNanoSidekickCalls();
    for (const slot of pending.values()) slot.reject(fail("runtime-exited", "The Pi runtime exited before responding."));
    pending.clear();
    // A call that was being written when the runtime exited never runs.
    for (const id of preparingTools.keys()) updateBlock(id, { status: "failed" });
    preparingTools.clear();
    if (!disposing) {
      setStatus("failed");
      emit({ type: "error", message: "The Pi runtime exited unexpectedly." });
    }
  };

  child.stdout.on("data", (chunk) => {
    stdoutBytes = Buffer.concat([stdoutBytes, chunk]);
    if (stdoutBytes.length > 32 * 1024 * 1024 && stdoutBytes.indexOf(0x0a) === -1) {
      failNative();
      return;
    }
    let lf;
    while ((lf = stdoutBytes.indexOf(0x0a)) !== -1) {
      let line = stdoutBytes.subarray(0, lf);
      stdoutBytes = stdoutBytes.subarray(lf + 1);
      if (line.length && line[line.length - 1] === 0x0d) line = line.subarray(0, -1);
      if (!line.length) continue;
      let frame;
      try { frame = JSON.parse(line.toString("utf8")); } catch { failNative(); return; }
      if (frame?.type === "response") {
        const slot = typeof frame.id === "string" ? pending.get(frame.id) : undefined;
        if (!slot || slot.type !== frame.command) { failNative(); return; }
        pending.delete(frame.id);
        if (frame.success === true) slot.resolve(frame.data ?? null);
        else slot.reject(fail("native-command-rejected", "The Pi runtime rejected the request."));
      } else {
        // A field a newer Pi changed must not escape this handler and end the
        // runner: the event becomes one fallback block instead.
        try { handleNativeEvent(frame); } catch { reportUnknownEvent(frame?.type); }
      }
    }
  });
  child.stdout.on("end", () => { if (stdoutBytes.length) failNative(); });
  child.on("error", failNative);
  child.on("exit", failNative);
  const cleanupInstructions = () => { if (instructionDirectory) void rm(instructionDirectory, { recursive: true, force: true }).catch(() => {}); };
  child.on("exit", cleanupInstructions);
  child.on("error", cleanupInstructions);

  if (cutFork) {
    const abandon = (code, safeMessage) => { disposing = true; try { child.kill(); } catch {} return fail(code, safeMessage); };
    // The source is open and nothing has been added to it: find the user message
    // the cut names on the branch Pi is on, then let Pi branch before it.
    const opened = await request("get_entries").catch(() => undefined);
    if (!Array.isArray(opened?.entries)) throw abandon("branch-unsupported", "This chat cannot be branched natively.");
    const points = activeBranch(opened.entries, opened.leafId)
      .filter((entry) => entry?.type === "message" && entry.message?.role === "user" && typeof entry.id === "string"
        && (opaque("pi-entry", entry.id) === cut || liveUserId(entry.message) === cut));
    // An ambiguous live identity does not identify a safe cut.
    if (points.length !== 1) throw abandon("branch-point-not-found", "That message is no longer in the chat this one branches from.");
    const [point] = points;
    // An extension that cancels the fork, or an entry Pi will not fork from, leaves the source as it was.
    const forked = await request("fork", { entryId: point.id }).catch(() => undefined);
    if (forked?.cancelled !== false) throw abandon("branch-unsupported", "This chat cannot be branched natively.");
    if (config.title) await request("set_session_name", { name: config.title }).catch(() => {});
  }
  if (!catalogOnly) {
    state = await request("get_state");
    // Without a requested model Pi restored the session's own (or the private
    // directory's default); anything but a Nano model is refused, never used.
    if (nano && (state?.model?.provider !== nanoProvider || (config.model && state.model.id !== config.model.id))) {
      disposing = true;
      try { child.kill(); } catch {}
      throw fail("unsupported-settings", "The Nano session did not start on its selected model source.");
    }
    model = mapModel(state.model);
    const modelResult = await request("get_available_models");
    availableModels = mapModels(modelResult?.models);
    const entriesResult = await request("get_entries").catch(() => ({ entries: [] }));
    for (const block of historyBlocks(entriesResult?.entries, entriesResult?.leafId, state.isStreaming === true)) blocks.set(block.id, block);
    setStatus(state.isStreaming ? "running" : "idle");
    emit({ type: "binding", nativeId: state.sessionId, ...(state.sessionFile ? { nativePath: state.sessionFile } : {}) });
  }

  const capabilities = {
    prompt: { supported: true, enforcement: "native" },
    resume: { supported: true, enforcement: "native" },
    models: { supported: true, enforcement: "native" },
    approvals: { supported: true, enforcement: "native" },
    instructions: { supported: true, enforcement: "native" },
    toolPolicy: { supported: config.permissionMode === "read-only" || Array.isArray(config.allowedTools), enforcement: config.permissionMode === "read-only" || Array.isArray(config.allowedTools) ? "native" : "advisory", reason: config.permissionMode === "native" || config.permissionMode === "full-access" ? "Pi uses its native configured tool policy." : undefined },
    nativeSubagents: { supported: false, enforcement: "unsupported", reason: "Native subagent policy is not exposed by Pi RPC." },
  };

  const cancelApprovals = () => {
    for (const [requestId, item] of approvals) {
      if (item.timer) clearTimeout(item.timer);
      try { writeNative({ type: "extension_ui_response", id: item.nativeId, cancelled: true }); } catch {}
      approvals.delete(requestId);
      emit({ type: "approvalResolved", requestId });
    }
  };

  const adapter = {
    async resources() {
      const items = [...builtInTools].map(id => ({ kind: "tool", id, name: id, enabled: true, configurable: true }));
      const warnings = [];
      try {
        const result = await request("get_commands");
        for (const command of result.commands ?? []) if (command.source === "skill") items.push({ kind: "skill", id: command.name, name: command.name.replace(/^skill:/, ""), enabled: true, configurable: false });
      } catch { warnings.push("Skills could not be loaded from Pi."); }
      return { items, warnings };
    },
    async snapshot() {
      if (closed) throw fail("not-running", "The Pi runtime is not running.");
      const latest = await request("get_state");
      state = latest;
      model = mapModel(latest.model);
      const reasoning = nano ? null : await request("get_available_thinking_levels").catch(() => null);
      if (model && Array.isArray(reasoning?.levels)) {
        model.thinkingLevels = reasoning.levels;
        availableModels = availableModels.map((entry) => entry.id === model.id && entry.provider === model.provider ? { ...entry, thinkingLevels: reasoning.levels } : entry);
      }
      return {
        nativeId: latest.sessionId,
        thinkingLevel: latest.thinkingLevel,
        ...(latest.sessionFile ? { nativePath: latest.sessionFile } : {}),
        materialized: await isMaterialized(latest.sessionFile),
        title: latest.sessionName ?? config.title ?? "Pi session",
        status,
        ...(model ? { model } : {}),
        blocks: [...blocks.values()], approvals: [...approvals.values()].map((item) => item.approval),
        capabilities, models: availableModels,
      };
    },
    // Images follow the current model's declared input (Pi `Model.input`).
    async composerCapabilities() {
      const latest = await request("get_state").catch(() => undefined);
      if (latest) state = latest;
      return { steer: true, compact: true, images: acceptsImages(state.model) };
    },
    // Extension commands, prompt templates and skills Pi runs itself when a
    // prompt starts with `/<name>`. Native paths and locations stay here.
    async composerCatalog() {
      const result = await request("get_commands");
      const sources = new Set(["extension", "prompt", "skill"]);
      const commands = [];
      for (const command of Array.isArray(result?.commands) ? result.commands : []) {
        if (!command || typeof command.name !== "string" || !sources.has(command.source)) continue;
        commands.push({
          name: command.name,
          ...(typeof command.description === "string" && command.description.trim() ? { description: oneLine(command.description, 300) } : {}),
          source: command.source,
        });
      }
      return { commands, skills: [] };
    },
    async compact() {
      if (status !== "idle") throw fail("turn-active", "Wait for the current turn before compacting.");
      setStatus("running");
      void request("compact", {})
        .then(() => finishCompaction("complete", "Context was compacted."))
        .catch(() => {
          finishCompaction("failed", "Context compaction failed.");
          emit({ type: "error", message: "Context compaction failed." });
        })
        .finally(() => setStatus("idle"));
      return { accepted: true };
    },
    async prompt({ text, mode, images: attached }) {
      if (typeof text !== "string" || !text.trim()) throw fail("invalid-request", "A non-empty prompt is required.");
      const images = promptImages(attached);
      if (images.length) {
        const latest = await request("get_state").catch(() => undefined);
        if (latest) state = latest;
        if (!acceptsImages(state.model)) throw fail("unsupported-input", "The current Pi model does not accept images.");
      }
      const extra = images.length ? { images } : {};
      if (mode === "steer") {
        if (status !== "running") throw fail("no-active-turn", "There is no active turn to steer.");
        await request("steer", { message: text, ...extra });
      } else {
        if (!["prompt", "follow-up"].includes(mode)) throw fail("invalid-request", "The prompt mode is invalid.");
        // Admission must precede native events, which may arrive before ACK.
        admittedTurns += 1;
        // Both modes use `prompt`: Pi queues it as a follow-up while a run is
        // streaming and starts a run when idle. RPC `follow_up` only queues, so
        // an idle follow-up would be admitted without ever running.
        try {
          const result = await request("prompt", { message: text, streamingBehavior: "followUp", ...extra });
          // A local slash command finishes in the acknowledgement itself.
          if (result?.disposition === "handled") {
            admittedTurns = Math.max(0, admittedTurns - 1);
            emit({ type: "turnCompleted", outcome: "succeeded" });
          }
        }
        catch (error) { admittedTurns = Math.max(0, admittedTurns - 1); throw error; }
      }
      return { accepted: true };
    },
    async interrupt() { clearNanoSidekickCalls(); cancelApprovals(); await request("abort"); },
    async catalogModels() {
      const models = (await this.models()).map(model => ({ ...model, supportsFast: false }));
      // Pi's registry order is arbitrary, and a new agent or template takes the
      // first entry. The model a plain `pi` would run (its own default) goes
      // first, so a step starts on that and not on whatever happens to sort first.
      // Best effort: a runtime that never answers must not cost the list it already gave.
      const current = await new Promise((resolve) => {
        const timer = setTimeout(() => resolve(undefined), 2000);
        timer.unref?.();
        request("get_state").then((reply) => mapModel(reply?.model), () => undefined).then((value) => { clearTimeout(timer); resolve(value); });
      });
      const at = current ? models.findIndex((entry) => entry.id === current.id && entry.provider === current.provider) : -1;
      return at > 0 ? [models[at], ...models.slice(0, at), ...models.slice(at + 1)] : models;
    },
    async models() {
      const result = await request("get_available_models");
      availableModels = mapModels(result?.models);
      return availableModels;
    },
    async setModel({ model: requested, thinkingLevel, serviceTier }) {
      if (serviceTier != null) throw fail("unsupported-settings", "This harness does not support service tiers.");
      if (!requested?.id || !requested?.provider) throw fail("invalid-request", "Pi model selection requires a provider and model id.");
      if (nano && (requested.provider !== nanoProvider || thinkingLevel)) throw fail("unsupported-settings", "Nano sessions keep their model source and have no thinking levels.");
      // Pi applies the model's defaults on set_model. Read its current model
      // because it can also change in Pi independently of the Desktop picker.
      state = await request("get_state");
      if (state.model?.provider !== requested.provider || state.model?.id !== requested.id) {
        await request("set_model", { provider: requested.provider, modelId: requested.id });
      }
      if (thinkingLevel) await request("set_thinking_level", { level: thinkingLevel });
      // The RPC acknowledges the request without returning the level. The
      // caller's snapshot reads Pi's effective level and the model's levels.
    },
    async respond({ requestId, decision, text }) {
      const item = approvals.get(requestId);
      if (!item || !item.approval.decisions.includes(decision)) throw fail("stale-approval", "The approval request is invalid or no longer pending.");
      const response = extensionResponse(item, decision, text);
      if (item.timer) clearTimeout(item.timer);
      approvals.delete(requestId);
      writeNative(response);
      emit({ type: "approvalResolved", requestId });
    },
    async rename({ title }) {
      if (typeof title !== "string" || !title.trim()) throw fail("invalid-request", "A non-empty session title is required.");
      await request("set_session_name", { name: title.trim() });
      state.sessionName = title.trim();
    },
    async dispose() {
      if (disposing) return;
      disposing = true;
      clearSettleTimer();
      clearNanoSidekickCalls();
      setStatus("stopping");
      cancelApprovals();
      if (!closed && state.isStreaming) await request("abort").catch(() => undefined);
      if (!closed) child.stdin.end();
      if (!closed) await new Promise((resolve) => child.once("exit", resolve));
      closed = true;
      setStatus("closed");
    },
  };
  if (catalogOnly) {
    const { resources, models, catalogModels, dispose } = adapter;
    return { resources, models, catalogModels, dispose };
  }
  return adapter;
}

// A Pi extension that registers the given stdio MCP servers for one session.
// A Pi without `registerMcpServer` (older than 1.4.0) reports it as an
// extension error; the host offers Computer Use only from Pi 1.4.0 on.
function sessionMcpExtension(servers) {
  return `const servers = ${JSON.stringify(servers)};
export default function piuiSessionMcp(pi) {
  if (typeof pi.registerMcpServer !== "function") throw new Error("Nano Desktop session tools need Pi 1.4.0 or newer.");
  for (const { name, command, args } of servers) pi.registerMcpServer(name, { command, args, exposure: "direct" });
}
`;
}

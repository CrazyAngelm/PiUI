import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { lstatSync, mkdirSync, readFileSync, realpathSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { openWebDialog, webDialogPacket } from "./import-web-dialog.js";
import { plainHostPath } from "./local-path.js";
import { runConnectedHost } from "./host-launch.js";

const manifest = JSON.parse(readFileSync(new URL("./package.json", import.meta.url), "utf8"));
const usage = [
  "Nano Harness",
  "",
  "Usage:",
  "  nano-harness --version",
  "  nano-harness serve --project <directory> [--state-dir <directory>]",
  "  nano-harness host --help",
  "  nano-harness serve --web-dialog <imported-directory> [--project <directory>] [--state-dir <directory>]",
  "  nano-harness transfer prepare --root <directory> --id <uuid> --manifest-sha256 <digest>",
  "  nano-harness import-web-dialog <archive> --output <existing-directory>",
  "",
  "serve runs one local agent over stdin/stdout.",
].join("\n");

const [command, ...args] = process.argv.slice(2);
try {
  switch (command) {
    case undefined:
    case "--help":
    case "-h":
      console.log(usage);
      process.exit(0);
      break;
    case "--version":
      console.log(manifest.version);
      process.exit(0);
      break;
    case "embedded":
      // The Desktop host supplies the private directory and session-scoped policy.
      // Its trusted extensions locate engine assets relative to the native entry.
      useEngineEntry();
      process.argv.splice(2, 1);
      break;
    case "serve":
      configureServe(args);
      useEngineEntry();
      break;
    case "host":
      process.exit(runConnectedHost(args));
      break;
    case "transfer":
    case "import-web-dialog": {
      // Keep the engine's static RPC entry out of this short-lived command.
      const worker = fileURLToPath(new URL("./transfer-cli.js", import.meta.url));
      const environment = Object.fromEntries(Object.entries(process.env).filter(([name]) =>
        !/^(?:PI_|NODE_OPTIONS$|NODE_PATH$)/i.test(name)));
      Object.assign(environment, { PI_OFFLINE: "1", PI_SKIP_VERSION_CHECK: "1", PI_TELEMETRY: "0" });
      const result = spawnSync(process.execPath, [worker, command, ...args], {
        env: environment, stdio: "inherit", windowsHide: true,
      });
      if (result.error) throw new Error("Nano could not start transfer preparation.");
      process.exit(result.status ?? 2);
      break;
    }
    default:
      throw new Error("Unknown command. Use nano-harness --help.");
  }
} catch (error) {
  console.error(error.message);
  process.exit(2);
}

function useEngineEntry() {
  process.argv[1] = fileURLToPath(import.meta.resolve("@earendil-works/pi-coding-agent/rpc-entry"));
}

function configureServe(args) {
  const { values } = parseArgs({
    args,
    options: { project: { type: "string" }, "state-dir": { type: "string" }, "web-dialog": { type: "string" } },
  });
  const dialog = values["web-dialog"] === undefined ? undefined : openWebDialog(values["web-dialog"]);
  const requestedProject = values.project ?? dialog?.root;
  if (!requestedProject) throw new Error("serve requires --project <directory> or --web-dialog <imported-directory>.");
  const project = plainHostPath(realpathSync.native(plainHostPath(requestedProject)));
  if (!lstatSync(project).isDirectory()) throw new Error("The project must be a directory.");
  const state = resolve(plainHostPath(values["state-dir"] ?? join(homedir(), ".nano-harness")));
  const parent = dirname(state);
  if (realpathSync(parent) !== parent || !lstatSync(parent).isDirectory()) {
    throw new Error("The Nano state parent must be a direct directory.");
  }
  if (contains(project, state) || contains(state, project)) {
    throw new Error("Choose an application state directory outside the project that does not contain it.");
  }
  if (dialog && (contains(dialog.root, state) || contains(state, dialog.root))) {
    throw new Error("Choose an application state directory separate from the imported Web dialog.");
  }
  for (const directory of [state, join(state, "agent"), join(state, "sessions")]) privateDirectory(directory);
  process.chdir(project);
  Object.assign(process.env, {
    PI_CODING_AGENT_DIR: join(state, "agent"),
    PI_OFFLINE: "1",
    PI_SKIP_VERSION_CHECK: "1",
    PI_TELEMETRY: "0",
  });
  // Only the local operator can start this RPC session. Tools and project
  // extensions are disabled until the execution host supplies an explicit policy.
  process.argv.splice(2, process.argv.length, "--no-approve", "--offline", "--no-tools",
    "--no-extensions", "--no-skills", "--session-dir", join(state, "sessions"));
  if (dialog) {
    const identity = createHash("sha256").update(JSON.stringify([dialog.root, dialog.digest, project])).digest("hex");
    const sessionId = `nano-web-${identity}`;
    process[webDialogPacket] = { ...dialog, sessionId };
    process.argv.push("--session-id", sessionId, "--no-context-files", "--no-prompt-templates",
      "--tools", "nano_web_read", "--extension", fileURLToPath(new URL("./web-dialog-context.js", import.meta.url)));
  }
}

function contains(root, path) {
  const child = relative(root, path);
  return !isAbsolute(child) && child !== ".." && !child.startsWith(".." + sep);
}

function privateDirectory(path) {
  try {
    mkdirSync(path, { mode: 0o700 });
  } catch (error) {
    if (error.code !== "EEXIST") throw error;
  }
  const metadata = lstatSync(path);
  if (!isAbsolute(path) || !metadata.isDirectory() || realpathSync(path) !== path
    || (process.platform !== "win32" && ((metadata.mode & 0o077) !== 0 || metadata.uid !== process.getuid()))) {
    throw new Error("The Nano state directory must be a private, direct directory.");
  }
}

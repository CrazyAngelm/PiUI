import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { lstatSync, readFileSync, realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";

const usage = [
  "Nano Harness connected host",
  "  nano-harness host login --email <account-email>",
  "  nano-harness host logout --email <account-email>",
  "  nano-harness host native-login <codex|antigravity>",
  "  nano-harness host serve --email <account-email> --workspace <id> --mode <mode> [--pair <dev_id>]",
  "      [--accept-controller <dev_id> | --accept-transfer <uuid>] [--resume <uuid>]",
  "      [--permission <read-only|native|full-access>] [--interactive]",
  "      [--accept-codex-workspace-write] [--accept-antigravity-native]",
  "  With --interactive, type: prompt <uuid> <text> | pair-return <uuid> | return <uuid> | cancel-return <uuid>",
  "  To continue a Nano Web dialog: web-inbox | web-accept <ctr_id> | web-prompt <ctr_id> <text>",
  "  To copy an idle chat to Nano Web: web-send <uuid or ctr_id> [--file <relative-path>]... [--attachment <id>]...",
  "  To manage a received Fusion pair: fusion <uuid> <state|resume|stop|prompt <text>>",
  "  nano-harness host fusion --email <account-email> --workspace <id> --mode <mode> --project <absolute-dir>",
  "      [--permission <read-only|full-access>]   (host serve --fusion ... is the same; transfer options are refused)",
  "  Fusion runs a lead and a sidekick locally in --project once you type `fusion <mode>` at the terminal.",
].join("\n");

const permissions = ["read-only", "native", "full-access"];

const environmentNames = new Set([
  "APPDATA", "COLORTERM", "DBUS_SESSION_BUS_ADDRESS", "HOME", "HOMEDRIVE", "HOMEPATH",
  "LANG", "LC_ALL", "LOCALAPPDATA", "LOGNAME", "PATH", "SSH_TTY", "SYSTEMROOT", "TEMP",
  "TERM", "TMP", "TMPDIR", "TZ", "USER", "USERNAME", "USERPROFILE", "WINDIR", "XDG_RUNTIME_DIR",
]);

export function runConnectedHost(args) {
  const [operation, ...options] = args;
  if (operation === undefined || operation === "-h" || operation === "--help") {
    console.log(usage);
    return 0;
  }
  if (!["login", "logout", "native-login", "serve", "fusion"].includes(operation)
    || (operation === "native-login" && (options.length !== 1 || !["codex", "antigravity"].includes(options[0])))
    || options.some(option => /^--(?:node|package)(?:=|$)/.test(option))) {
    throw new Error("Invalid connected host command. Use nano-harness host --help.");
  }
  if (operation === "serve" || operation === "fusion") {
    // The helper repeats these checks. Failing here keeps a typo from reaching it.
    const flag = options.indexOf("--permission");
    if (options.some(option => option.startsWith("--permission="))
      || (flag !== -1 && !permissions.includes(options[flag + 1]))) {
      throw new Error("Use --permission read-only, native or full-access.");
    }
  }
  const packageRoot = realpathSync.native(fileURLToPath(new URL("./", import.meta.url)));
  const binaryName = process.platform === "win32" ? "nano-harness-host.exe" : "nano-harness-host";
  const binaryUrl = new URL(`./bin/${binaryName}`, import.meta.url);
  let binary;
  try {
    const integrity = JSON.parse(readFileSync(new URL("./nano-host-integrity.json", import.meta.url), "utf8"));
    binary = realpathSync.native(binaryUrl);
    if (integrity.version !== 1 || integrity.platform !== process.platform || integrity.arch !== process.arch
      || !lstatSync(binaryUrl).isFile()
      || createHash("sha256").update(readFileSync(binary)).digest("hex") !== integrity.sha256) {
      throw new Error("Connected host integrity verification failed.");
    }
  } catch (error) {
    if (error.code === "ENOENT") {
      throw new Error("Install the Nano Harness package for this operating system to use connected hosting.");
    }
    throw error;
  }
  const forwarded = operation === "serve" || operation === "fusion"
    ? [...options, "--node", realpathSync.native(process.execPath), "--package", packageRoot]
    : options;
  const env = Object.fromEntries(Object.entries(process.env)
    .filter(([name]) => environmentNames.has(process.platform === "win32" ? name.toUpperCase() : name)));
  const result = spawnSync(binary, [operation, ...forwarded], { env, stdio: "inherit", windowsHide: true });
  if (result.error) throw new Error("Nano could not start the connected host.");
  return result.status ?? 2;
}

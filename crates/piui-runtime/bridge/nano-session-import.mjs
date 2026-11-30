import { lstat, mkdir, readFile, realpath } from "node:fs/promises";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { isDeepStrictEqual } from "node:util";

// The Windows Nano bundle's verified SDK. Advance this only after checking that
// the new version preserves the ID and every conversation record across roots.
const SUPPORTED_PI_VERSION = "1.5.2";
const PI_PACKAGE = "@earendil-works/pi-coding-agent";

async function directEntry(path, kind) {
  const info = await lstat(path);
  const allowed = kind === "directory" ? info.isDirectory() : info.isFile() && info.nlink === 1;
  if (!allowed || info.isSymbolicLink() || await realpath(path) !== path) {
    throw new Error("The Nano transfer contains an unsafe filesystem entry.");
  }
}

/**
 * Import a checkpoint into a new private target session directory. The caller
 * owns and exclusively locks transferDirectory, and has already authenticated
 * the checkpoint bytes and the bundle containing verifiedPiPackage. This
 * function takes no paths or loader options from history. There must be a
 * regular checkpoint.jsonl and a direct project directory at its final
 * location. Pi binds the new file to that location. A prepared import still
 * needs host admission and ownership before it can execute.
 *
 * On failure the caller discards the private staging directory. Existing
 * sessions are never overwritten, including on retry.
 */
export async function importNanoSession({ transferDirectory, verifiedPiPackage, expectedNativeId }) {
  if (!isAbsolute(transferDirectory) || !isAbsolute(verifiedPiPackage)) {
    throw new Error("Nano transfer paths must be absolute.");
  }
  const root = resolve(transferDirectory);
  await directEntry(root, "directory");
  const checkpoint = join(root, "checkpoint.jsonl");
  const project = join(root, "project");
  await directEntry(checkpoint, "file");
  await directEntry(project, "directory");
  const sessionDir = join(root, "sessions");

  const packageJson = JSON.parse(await readFile(join(verifiedPiPackage, "package.json"), "utf8"));
  if (packageJson.name !== PI_PACKAGE || packageJson.version !== SUPPORTED_PI_VERSION) {
    throw new Error("This Nano runtime version cannot import the native checkpoint.");
  }
  const sdk = pathToFileURL(join(verifiedPiPackage, "dist", "index.js"));
  const { CURRENT_SESSION_VERSION, SessionManager } = await import(sdk.href);
  const nativeText = new TextDecoder("utf-8", { fatal: true }).decode(await readFile(checkpoint));
  // Pi's reader tolerates malformed lines. A transfer must detect them rather
  // than accepting a checkpoint with silently dropped conversation records.
  const [header, ...entries] = nativeText.split("\n").filter(line => line.trim()).map(line => JSON.parse(line));
  if (header?.type !== "session" || header.version !== CURRENT_SESSION_VERSION
    || typeof expectedNativeId !== "string" || !expectedNativeId
    || header.id !== expectedNativeId || !entries.length || entries.some(entry => entry?.type === "session")) {
    throw new Error("The Nano checkpoint does not match this session or native format.");
  }

  // New directory plus Pi's create-exclusive file open give a clear conflict
  // even if delivery is attempted twice. Only the host can publish the result.
  await mkdir(sessionDir, { mode: 0o700 });
  const session = SessionManager.forkFrom(checkpoint, project, sessionDir, { id: expectedNativeId });
  const path = session.getSessionFile();
  if (typeof path !== "string" || dirname(path) !== sessionDir
    || session.getSessionId() !== expectedNativeId || resolve(session.getCwd()) !== project
    || !isDeepStrictEqual(session.getEntries(), entries)) {
    throw new Error("Nano could not restore the complete checkpoint in the destination.");
  }
  await directEntry(path, "file");
  return { nativeId: expectedNativeId, nativePath: path };
}

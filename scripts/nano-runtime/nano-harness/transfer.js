import { createHash } from "node:crypto";
import { createReadStream, createWriteStream } from "node:fs";
import { chmod, link, lstat, mkdir, mkdtemp, open, readdir, readFile, realpath, rm } from "node:fs/promises";
import { basename, dirname, isAbsolute, join, resolve } from "node:path";
import { Transform } from "node:stream";
import { pipeline } from "node:stream/promises";
import { isDeepStrictEqual } from "node:util";
import { CURRENT_SESSION_VERSION, SessionManager } from "@earendil-works/pi-coding-agent";
import { plainHostPath } from "./local-path.js";
import { restoreGit } from "./transfer-git.js";

const DIGEST = /^[a-f0-9]{64}$/;
const UUID = /^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/;
// Pi's native validator also accepts operator-assigned IDs. New Pi 1.5.2
// sessions use UUIDv7 and must not be confused with the handover's UUIDv4.
const NATIVE_ID = /^[A-Za-z0-9](?:[A-Za-z0-9._-]*[A-Za-z0-9])?$/;
const GIT_OID = /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/;
// Version 1 manifests carry no mode and are admitted read-only. Version 2 names
// exactly one mode, bound by the manifest SHA-256 of the signed handover.
const LEGACY_VERSION = 1;
const CURRENT_VERSION = 2;
// Version 3 is version 2 plus one active Nano Fusion pair: the exact journal and
// at most one sidekick history. It is still one project, WorkId and handover.
const FUSION_VERSION = 3;
const FUSION_PROTOCOL = 1;
const PERMISSION_MODES = ["read-only", "native", "full-access"];
const decode = bytes => new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);

export class TransferError extends Error {}

/**
 * Prepare verified work in a private owner directory. The caller supplies the
 * expected manifest hash from the authenticated offer, keeps inbox objects
 * immutable, and admits execution separately using its ownership journal.
 */
export async function prepareTransfer({ root, transferId, manifestSha256 }) {
  root = plainHostPath(root);
  if (!isAbsolute(root) || !UUID.test(transferId) || !DIGEST.test(manifestSha256)) {
    throw new TransferError("A private absolute root, v4 transfer ID and manifest SHA-256 are required.");
  }
  root = resolve(root);
  const metadata = await direct(root, "directory");
  if (process.platform !== "win32" && ((metadata.mode & 0o077) || metadata.uid !== process.getuid())) {
    throw new TransferError("The transfer root must be private to its owner.");
  }
  const work = join(root, "work");
  const handover = join(work, transferId);
  await makeDirectory(work);
  await makeDirectory(handover);
  await syncDirectory(root);
  await syncDirectory(work);
  const ready = join(handover, "ready.json");
  const prior = await readPrepared(ready, transferId, manifestSha256);
  if (prior) return prior;

  const inbox = join(root, "inbox");
  const source = join(inbox, transferId);
  const objects = join(source, "objects");
  for (const path of [inbox, source, objects]) await direct(path, "directory");
  const manifestPath = join(source, "manifest.json");
  await direct(manifestPath, "file");
  const bytes = await readFile(manifestPath);
  if (createHash("sha256").update(bytes).digest("hex") !== manifestSha256) {
    throw new TransferError("The incoming manifest does not match the offered SHA-256.");
  }
  const manifest = parseManifest(decode(bytes));
  const permissionMode = manifestPermissionMode(manifest);

  // The native session records the real working directory. Publish a receipt
  // pointing at this attempt instead of moving its directory after import.
  const stage = await mkdtemp(join(handover, "stage-"));
  let published = false;
  try {
    const project = join(stage, "project");
    const attachments = join(stage, "attachments");
    await mkdir(project, { mode: 0o700 });
    await mkdir(attachments, { mode: 0o700 });
    if (manifest.git) {
      const bundle = join(stage, "branch.bundle");
      const patch = manifest.git.indexPatch ? join(stage, "index.patch") : undefined;
      await copyObject(objects, manifest.git.bundle, bundle);
      if (patch) await copyObject(objects, manifest.git.indexPatch, patch);
      try {
        await restoreGit(project, stage, manifest.git, bundle, patch);
      } catch {
        throw new TransferError("Git rejected the transferred checkpoint.");
      }
    }
    for (const [target, files] of [[project, manifest.files], [attachments, manifest.attachments]]) {
      for (const file of files) {
        const path = await createParents(target, file.path);
        await copyObject(objects, file, path);
      }
    }
    const checkpoint = join(stage, "checkpoint.jsonl");
    await copyObject(objects, manifest.checkpoint, checkpoint);
    const nativeFile = await importCheckpoint(checkpoint, project, join(stage, "sessions"), manifest.nativeId);
    // Restored beside the lead from the same verified project. Neither session runs here.
    const fusion = manifest.version === FUSION_VERSION ? await restoreFusion(objects, stage, project, manifest) : undefined;
    const receipt = {
      transferId, manifestSha256, nativeId: manifest.nativeId, permissionMode, stage: basename(stage), nativeFile,
      attachments: manifest.attachments.map(({ id, path }) => ({ id, path })),
      ...(fusion && { fusion }),
    };
    const pending = join(stage, "receipt.json");
    const output = await open(pending, "wx", 0o600);
    try {
      await output.writeFile(JSON.stringify(receipt));
      await output.sync();
    } finally {
      await output.close();
    }
    if (process.platform !== "win32") await syncDirectoryTree(stage);
    try {
      // Publishing a link is create-exclusive on both Windows and Unix. A
      // concurrent replay gets the winner's complete record or a hash conflict.
      await link(pending, ready);
    } catch (error) {
      if (error.code !== "EEXIST") throw error;
      const winner = await readPrepared(ready, transferId, manifestSha256);
      if (winner) return winner;
      throw new TransferError("The concurrent prepare receipt is unavailable.");
    }
    published = true;
    return await readPrepared(ready, transferId, manifestSha256);
  } finally {
    if (!published) {
      if (dirname(stage) !== handover || await realpath(stage) !== stage) {
        throw new TransferError("Unsafe transfer staging directory.");
      }
      await rm(stage, { recursive: true });
    }
  }
}

const JOURNAL_FILE = "journal.jsonl";

/**
 * Copy the exact journal and import the sidekick history as a second native
 * session in its own directory. Both come from the signed manifest, and the
 * import checks the history tree exactly as for the lead.
 */
async function restoreFusion(objects, stage, project, manifest) {
  const directory = join(stage, "fusion");
  await mkdir(directory, { mode: 0o700 });
  await copyObject(objects, manifest.fusion.journal, join(directory, JOURNAL_FILE));
  const { sidekick } = manifest.fusion;
  if (!sidekick) return { journal: JOURNAL_FILE, sidekick: null };
  const history = join(directory, "sidekick-checkpoint.jsonl");
  await copyObject(objects, sidekick.checkpoint, history);
  const nativeFile = await importCheckpoint(history, project, join(directory, "sidekick-sessions"), sidekick.nativeId);
  const { sessionId, nativeId, permissionMode } = sidekick;
  return { journal: JOURNAL_FILE, sidekick: { sessionId, nativeId, permissionMode, nativeFile } };
}

async function readPreparedFusion(stage, record) {
  const directory = join(stage, "fusion");
  const sidekick = record?.sidekick;
  if (!shape(record, ["journal", "sidekick"]) || record.journal !== JOURNAL_FILE
    || (sidekick !== null && (!shape(sidekick, ["sessionId", "nativeId", "permissionMode", "nativeFile"])
      || !opaque(sidekick.sessionId) || !opaque(sidekick.nativeId)
      || !PERMISSION_MODES.includes(sidekick.permissionMode) || !nativeFileName(sidekick.nativeFile)))) {
    throw new TransferError("The prepared transfer receipt is invalid.");
  }
  await direct(directory, "directory");
  const journalPath = join(directory, JOURNAL_FILE);
  await direct(journalPath, "file");
  if (sidekick === null) return { journalPath, sidekick: null };
  const sessions = join(directory, "sidekick-sessions");
  await direct(sessions, "directory");
  const nativePath = join(sessions, sidekick.nativeFile);
  await direct(nativePath, "file");
  const { sessionId, nativeId, permissionMode } = sidekick;
  return { journalPath, sidekick: { sessionId, nativeId, permissionMode, nativePath } };
}

const opaque = value => typeof value === "string" && NATIVE_ID.test(value);
const nativeFileName = value => typeof value === "string" && value.endsWith(".jsonl") && portablePath(value)
  && !value.includes("/");

async function direct(path, kind) {
  const metadata = await lstat(path);
  const allowed = kind === "directory" ? metadata.isDirectory()
    : metadata.isFile() && (kind === "receipt" || metadata.nlink === 1);
  if (!allowed || metadata.isSymbolicLink() || await realpath(path) !== path) {
    throw new TransferError("A transfer path is not a direct filesystem entry.");
  }
  return metadata;
}

async function makeDirectory(path) {
  try {
    await mkdir(path, { mode: 0o700 });
  } catch (error) {
    if (error.code !== "EEXIST") throw error;
  }
  await direct(path, "directory");
}

async function readPrepared(ready, transferId, manifestSha256) {
  try {
    await direct(ready, "receipt");
  } catch (error) {
    if (error.code === "ENOENT") return;
    throw error;
  }
  const record = JSON.parse(await readFile(ready, "utf8"));
  if (record.transferId !== transferId || record.manifestSha256 !== manifestSha256) {
    throw new TransferError("The transfer ID is already prepared for a different manifest.");
  }
  // Receipts written before version 2 came from version 1 manifests: read-only.
  const permissionMode = record.permissionMode ?? "read-only";
  if (!PERMISSION_MODES.includes(permissionMode) || !NATIVE_ID.test(record.nativeId) || !/^stage-[a-zA-Z0-9]+$/.test(record.stage)
    || !record.nativeFile.endsWith(".jsonl") || !portablePath(record.nativeFile)
    || record.nativeFile.includes("/")) {
    throw new TransferError("The prepared transfer receipt is invalid.");
  }
  const stage = join(dirname(ready), record.stage);
  const projectPath = join(stage, "project");
  const sessionDir = join(stage, "sessions");
  const nativePath = join(sessionDir, record.nativeFile);
  for (const path of [stage, projectPath, sessionDir]) await direct(path, "directory");
  await direct(nativePath, "file");
  // Only a version 3 receipt carries a pair; older receipts never have the key.
  const fusion = "fusion" in record ? await readPreparedFusion(stage, record.fusion) : undefined;
  await syncDirectory(dirname(ready));
  return {
    transferId, manifestSha256, nativeId: record.nativeId, permissionMode, nativePath, projectPath,
    attachments: record.attachments.map(({ id, path }) => {
      if (!portablePath(path)) throw new TransferError("The prepared attachment path is invalid.");
      return { id, path: join(stage, "attachments", path) };
    }),
    ...(fusion && { fusion }),
  };
}

function parseManifest(text) {
  const manifest = JSON.parse(text);
  const required = ["version", "nativeId", "checkpoint", "files", "attachments"];
  if (JSON.stringify(manifest) !== text || !manifest || typeof manifest !== "object"
    || (manifest.version !== LEGACY_VERSION && manifest.version !== CURRENT_VERSION && manifest.version !== FUSION_VERSION)) {
    throw new TransferError("The work transfer manifest is invalid.");
  }
  // Version 1 never names a mode; shape() rejects a smuggled key. Versions 2 and 3
  // require one, and only version 3 names a Fusion pair.
  if (manifest.version >= CURRENT_VERSION) required.push("permissionMode");
  if (manifest.version === FUSION_VERSION) required.push("fusion");
  if (!shape(manifest, required, ["git"])
    || (manifest.version >= CURRENT_VERSION && !PERMISSION_MODES.includes(manifest.permissionMode))
    || typeof manifest.nativeId !== "string" || !NATIVE_ID.test(manifest.nativeId)
    || !objectDescriptor(manifest.checkpoint)
    || !Array.isArray(manifest.files) || !Array.isArray(manifest.attachments)) {
    throw new TransferError("The work transfer manifest is invalid.");
  }
  const ids = new Set();
  for (const [descriptors, kind] of [[manifest.files, "project"], [manifest.attachments, "attachment"]]) {
    const paths = new Map();
    for (const item of descriptors) {
      const attachment = kind === "attachment";
      const required = attachment ? ["id", "path", "sha256", "size"] : ["path", "sha256", "size"];
      if (!shape(item, required, attachment ? [] : ["executable"]) || !validObjectFields(item)
        || !portablePath(item.path)
        || ("executable" in item && typeof item.executable !== "boolean")) {
        throw new TransferError("A transfer file descriptor is invalid.");
      }
      let path = item.path;
      let file = true;
      while (path) {
        const key = path.toLowerCase();
        const previous = paths.get(key);
        if (previous && (file || previous.file || previous.path !== path)) {
          throw new TransferError("Transfer files have conflicting paths.");
        }
        paths.set(key, { path, file });
        path = path.slice(0, Math.max(0, path.lastIndexOf("/")));
        file = false;
      }
      if (attachment) {
        if (typeof item.id !== "string" || !item.id || /[\x00-\x1f\x7f]/.test(item.id) || ids.has(item.id)) {
          throw new TransferError("A transfer attachment has an invalid or repeated ID.");
        }
        ids.add(item.id);
      }
    }
  }
  if ("git" in manifest) {
    const git = manifest.git;
    if (!shape(git, ["head", "branch", "bundle", "indexPatch", "indexSha256"])
      || typeof git.head !== "string" || !GIT_OID.test(git.head)
      || typeof git.indexSha256 !== "string" || !DIGEST.test(git.indexSha256)
      || (git.branch !== null && !(typeof git.branch === "string" && git.branch.startsWith("refs/heads/")))
      || !objectDescriptor(git.bundle) || (git.indexPatch !== null && !objectDescriptor(git.indexPatch))) {
      throw new TransferError("The Git checkpoint descriptor is invalid.");
    }
  }
  if (manifest.version === FUSION_VERSION) {
    const { fusion } = manifest;
    const sidekick = fusion?.sidekick;
    // The sidekick is a second history of this one work item, never another
    // transfer: its native ID differs from the lead's so the receipts stay distinct.
    if (!shape(fusion, ["protocol", "journal", "sidekick"]) || fusion.protocol !== FUSION_PROTOCOL
      || !objectDescriptor(fusion.journal)
      || (sidekick !== null && (!shape(sidekick, ["sessionId", "nativeId", "checkpoint", "permissionMode"])
        || !opaque(sidekick.sessionId) || !opaque(sidekick.nativeId) || sidekick.nativeId === manifest.nativeId
        || !PERMISSION_MODES.includes(sidekick.permissionMode) || !objectDescriptor(sidekick.checkpoint)))) {
      throw new TransferError("The Nano Fusion checkpoint descriptor is invalid.");
    }
  }
  return manifest;
}

/** The mode a validated manifest grants; version 1 predates modes and is read-only. */
function manifestPermissionMode(manifest) {
  return manifest.version >= CURRENT_VERSION ? manifest.permissionMode : "read-only";
}

function shape(value, required, allowed = []) {
  return value && typeof value === "object" && !Array.isArray(value)
    && required.every(key => Object.hasOwn(value, key))
    && Object.keys(value).every(key => required.includes(key) || allowed.includes(key));
}

function validObjectFields(value) {
  return typeof value.sha256 === "string" && DIGEST.test(value.sha256)
    && Number.isSafeInteger(value.size) && value.size >= 0;
}

function objectDescriptor(value) {
  return shape(value, ["sha256", "size"]) && validObjectFields(value);
}

function portablePath(path) {
  if (typeof path !== "string" || !path) return false;
  return path.split("/").every(part => part && part !== "." && part !== ".." && !/^(?:\.git|git~[0-9]+)$/i.test(part)
    && !/[\\:\x00-\x1f\x7f<>|?*"]/.test(part) && !/[. ]$/.test(part)
    && !/^(?:con|conin\$|conout\$|prn|aux|nul|com[1-9¹²³]|lpt[1-9¹²³])(?:[ .]|$)/i.test(part));
}

async function createParents(root, path) {
  const parts = path.split("/");
  for (const part of parts.slice(0, -1)) {
    root = join(root, part);
    await makeDirectory(root);
  }
  return join(root, parts.at(-1));
}

async function copyObject(objects, descriptor, target) {
  const source = join(objects, descriptor.sha256);
  const info = await direct(source, "file");
  if (info.size !== descriptor.size) throw new TransferError("A transfer object has the wrong size.");
  const hasher = createHash("sha256");
  let length = 0;
  const verify = new Transform({
    transform(data, _encoding, callback) {
      length += data.length;
      if (length > descriptor.size) {
        callback(new TransferError("A transfer object has the wrong size."));
        return;
      }
      hasher.update(data);
      callback(null, data);
    },
  });
  await pipeline(createReadStream(source), verify, createWriteStream(target, { flags: "wx", mode: 0o600 }));
  if (length !== descriptor.size || hasher.digest("hex") !== descriptor.sha256) {
    throw new TransferError("A transfer object does not match its SHA-256.");
  }
  if (descriptor.executable && process.platform !== "win32") await chmod(target, 0o700);
  await flushFile(target);
}

async function flushFile(path) {
  const file = await open(path, "r+");
  try {
    await file.sync();
  } finally {
    await file.close();
  }
}

async function syncDirectory(path) {
  // Node's Windows file API does not open directory handles for fsync.
  if (process.platform === "win32") return;
  const directory = await open(path, "r");
  try {
    await directory.sync();
  } finally {
    await directory.close();
  }
}

async function syncDirectoryTree(path) {
  for (const child of await readdir(path, { withFileTypes: true })) {
    if (child.isDirectory()) await syncDirectoryTree(join(path, child.name));
  }
  await syncDirectory(path);
}

async function importCheckpoint(checkpoint, project, sessions, nativeId) {
  const [header, ...records] = decode(await readFile(checkpoint))
    .split("\n").filter(line => line.trim()).map(line => JSON.parse(line));
  if (header?.type !== "session" || header.version !== CURRENT_SESSION_VERSION || header.id !== nativeId
    || !records.length) {
    throw new TransferError("The native Nano checkpoint has the wrong ID, format or records.");
  }
  const entryIds = new Set();
  for (const record of records) {
    if (typeof record?.type !== "string" || record.type === "session" || typeof record.id !== "string" || !record.id
      || entryIds.has(record.id) || (record.parentId !== null && !entryIds.has(record.parentId))) {
      throw new TransferError("The native Nano checkpoint contains an invalid history tree.");
    }
    entryIds.add(record.id);
  }
  await mkdir(sessions, { mode: 0o700 });
  const session = SessionManager.forkFrom(checkpoint, project, sessions, { id: nativeId });
  const result = session.getSessionFile();
  if (!result || dirname(result) !== sessions || session.getSessionId() !== nativeId || resolve(session.getCwd()) !== project
    || !isDeepStrictEqual(session.getEntries(), records)) {
    throw new TransferError("Nano could not restore the complete native checkpoint.");
  }
  await direct(result, "file");
  await flushFile(result);
  return basename(result);
}

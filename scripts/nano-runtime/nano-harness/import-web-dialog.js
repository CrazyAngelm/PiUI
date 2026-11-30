import { createHash } from "node:crypto";
import { createReadStream, createWriteStream, lstatSync, readFileSync, realpathSync } from "node:fs";
import { lstat, mkdir, mkdtemp, realpath, rm, statfs, writeFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { Transform } from "node:stream";
import { text } from "node:stream/consumers";
import { pipeline } from "node:stream/promises";
import yauzl from "yauzl";
import { plainHostPath } from "./local-path.js";

const schema = "nano-web-dialog-transfer-v1";
const mode = "continuation-copy";
const transcriptName = "messages.jsonl";
const manifestName = "manifest.json";
export const webDialogPacket = Symbol.for("nano-harness.web-dialog-packet");
// Matches the existing Hermes session sharing contract.
const sessionIdLength = 200;
// HermesExportEntryNames.Segment produces an attachment name of at most 60 UTF-16 code units.
const attachmentPath = /^attachments\/([1-9][0-9]*)\/file-([^/\\:*?"<>|\p{Cc}\u2028-\u202e\u2066-\u2069]{1,60})$/u;

/** Verify an owner-exported ZIP and materialize a fresh, inert copy for a Nano session. */
export async function importWebDialog(archivePath, outputParent) {
  const archive = await realpath(archivePath);
  const parent = await realpath(outputParent);
  if (!(await lstat(archive)).isFile() || !(await lstat(parent)).isDirectory()) {
    throw new Error("Choose a Nano Web archive and an existing output directory.");
  }

  const zip = await yauzl.openPromise(archive, { autoClose: false, strictFileNames: true, validateEntrySizes: true });
  let destination;
  try {
    const entries = new Map();
    const folders = new Set();
    let last;
    for await (const entry of zip.eachEntry()) {
      const name = entry.fileName;
      if (name !== transcriptName && name !== manifestName) {
        const folder = attachmentFolder(name);
        if (!folder || folders.has(folder)) {
          throw new Error("Unexpected attachment path in the Nano Web archive.");
        }
        folders.add(folder);
      }
      const fileType = (entry.externalFileAttributes >>> 16) & 0o170000;
      if (entries.has(name) || (fileType !== 0 && fileType !== 0o100000) || (entry.externalFileAttributes & 0x10) !== 0) {
        throw new Error("The Nano Web archive contains a duplicate or non-regular entry.");
      }
      entries.set(name, entry);
      last = name;
    }
    if (last !== manifestName || !entries.has(transcriptName)) {
      throw new Error("The Nano Web archive is incomplete.");
    }

    const manifestEntry = entries.get(manifestName);
    entries.delete(manifestName);
    if (manifestEntry.uncompressedSize > maxManifestBytes(entries.keys())) {
      throw new Error("The Nano Web archive manifest is too large for its entries.");
    }
    const manifestText = await text(await zip.openReadStreamPromise(manifestEntry));
    const manifest = parseJson(manifestText, "The Nano Web archive contains an invalid manifest.");
    validateManifest(manifest, entries);
    const size = manifest.files.reduce((total, file) => total + BigInt(file.size), BigInt(Buffer.byteLength(manifestText)));
    const disk = await statfs(parent, { bigint: true });
    if (size > disk.bavail * disk.bsize) {
      throw new Error("The output directory has insufficient free space for this dialog.");
    }

    destination = await mkdtemp(join(parent, "nano-web-dialog-"));
    for (const file of manifest.files) {
      const path = join(destination, ...file.path.split("/"));
      await mkdir(dirname(path), { mode: 0o700, recursive: true });
      const hash = createHash("sha256");
      const digest = new Transform({ transform(chunk, _encoding, callback) {
        hash.update(chunk);
        callback(null, chunk);
      } });
      const stream = await zip.openReadStreamPromise(entries.get(file.path));
      await pipeline(stream, digest, createWriteStream(path, { flags: "wx", mode: 0o600 }));
      if (hash.digest("hex") !== file.sha256) {
        throw new Error("Nano Web archive file verification failed.");
      }
    }
    const messages = await validateTranscript(join(destination, transcriptName), entries);
    await writeFile(join(destination, manifestName), manifestText, { flag: "wx", mode: 0o600 });
    return { directory: destination, sourceSessionId: manifest.sourceSessionId, messages, attachments: folders.size };
  } catch (error) {
    if (destination) {
      // Only the new mkdtemp directory is eligible for cleanup.
      await rm(destination, { recursive: true, force: true });
    }
    throw error;
  } finally {
    zip.close();
  }
}

/** Open a private directory prepared by importWebDialog without following links. */
export function openWebDialog(directory) {
  if (!directory) throw new Error("Choose an imported Nano Web dialog directory.");
  const requested = resolve(plainHostPath(directory));
  const root = plainHostPath(realpathSync.native(requested));
  const equivalent = process.platform === "win32" ? root.toLowerCase() === requested.toLowerCase() : root === requested;
  const metadata = lstatSync(requested);
  if (!metadata.isDirectory() || !equivalent
    || (process.platform !== "win32" && (metadata.uid !== process.getuid() || (metadata.mode & 0o077) !== 0))) {
    throw new Error("The Nano Web dialog must be a private, direct directory.");
  }
  const manifestPath = directFile(root, manifestName);
  const bytes = readFileSync(manifestPath);
  const manifest = parseJson(bytes.toString("utf8"), "The Nano Web dialog contains an invalid manifest.");
  const entries = new Map();
  const folders = new Set();
  for (const file of Array.isArray(manifest?.files) ? manifest.files : []) {
    const name = file?.path;
    if (typeof name !== "string" || entries.has(name)) {
      throw new Error("The Nano Web dialog contains an invalid file path.");
    }
    if (name !== transcriptName) {
      const folder = attachmentFolder(name);
      if (!folder || folders.has(folder)) throw new Error("The Nano Web dialog contains an invalid attachment path.");
      folders.add(folder);
    }
    const path = directFile(root, name);
    entries.set(name, { uncompressedSize: lstatSync(path).size, sha256: file.sha256 });
  }
  validateManifest(manifest, entries);
  if (!entries.has(transcriptName) || bytes.length > maxManifestBytes(entries.keys())) {
    throw new Error("The Nano Web dialog is incomplete.");
  }
  const digest = createHash("sha256").update(bytes).digest("hex");
  entries.set(manifestName, { uncompressedSize: bytes.length, sha256: digest });
  return { root, sourceSessionId: manifest.sourceSessionId, digest, entries };
}

/** Resolve one previously validated archive entry without following links. */
export function directFile(root, name) {
  const path = join(root, ...name.split("/"));
  if (!lstatSync(path).isFile() || realpathSync(path) !== path) {
    throw new Error("The Nano Web dialog must contain only direct regular files.");
  }
  return path;
}

function attachmentFolder(name) {
  const match = attachmentPath.exec(name);
  if (match?.[0] === name && match[2].length <= 60 && !/[ .]$/.test(match[2])) return match[1];
}

function maxManifestBytes(paths) {
  // Bound the JSON by the wire shape, existing source ID length and ZIP's names.
  // A UTF-16 code unit can take six bytes when JSON escapes it. Doubling covers CRLF.
  const headerBytes = JSON.stringify({ schema, mode, sourceSessionId: "\0".repeat(sessionIdLength), files: [] }, null, 2).length;
  const rowBytes = JSON.stringify({ files: [{ path: "", size: Number.MAX_SAFE_INTEGER, sha256: "0".repeat(64) }] }, null, 2).length;
  let bytes = headerBytes;
  for (const path of paths) bytes += rowBytes + 6 * path.length;
  return 2 * bytes;
}

function validateManifest(manifest, entries) {
  if (manifest?.schema !== schema || manifest.mode !== mode
    || typeof manifest.sourceSessionId !== "string" || !manifest.sourceSessionId.trim()
    || manifest.sourceSessionId.length > sessionIdLength
    || !Array.isArray(manifest.files) || manifest.files.length !== entries.size) {
    throw new Error("Unsupported Nano Web dialog archive manifest.");
  }
  const found = new Set();
  for (const file of manifest.files) {
    const entry = entries.get(file?.path);
    if (!entry || found.has(file.path) || !Number.isSafeInteger(file.size) || file.size !== entry.uncompressedSize
      || typeof file.sha256 !== "string" || !/^[0-9a-f]{64}$/.test(file.sha256)) {
      throw new Error("The Nano Web archive manifest does not match its entries.");
    }
    found.add(file.path);
  }
}

function parseJson(content, errorMessage) {
  try {
    return JSON.parse(content);
  } catch {
    throw new Error(errorMessage);
  }
}

async function validateTranscript(path, entries) {
  const remaining = new Set(entries.keys());
  remaining.delete(transcriptName);
  const stream = createReadStream(path);
  const lines = createInterface({ input: stream, crlfDelay: Infinity });
  let count = 0;
  try {
    for await (const line of lines) {
      const message = parseJson(line, "The Nano Web archive contains an invalid dialog message.");
      if (typeof message?.role !== "string" || typeof message.content !== "string" || !Array.isArray(message.attachments)) {
        throw new Error("The Nano Web archive contains an invalid dialog message.");
      }
      for (const attachment of message.attachments) {
        if (attachment?.kind === "remote" && attachment.missing === true && attachment.archivePath == null && attachment.sourcePath == null) {
          continue;
        }
        if (attachment?.kind !== "workspace-file" || attachment.archivePath === transcriptName
          || !entries.has(attachment.archivePath) || attachment.sourcePath != null
          || (attachment.mimeType != null && typeof attachment.mimeType !== "string")) {
          throw new Error("The Nano Web archive contains an invalid attachment reference.");
        }
        remaining.delete(attachment.archivePath);
      }
      count++;
    }
  } finally {
    lines.close();
    stream.destroy();
  }
  if (count === 0 || remaining.size !== 0) {
    throw new Error("The Nano Web archive transcript is incomplete.");
  }
  return count;
}

// The Pi engine that Nano Harness ships is built from this repository's own
// packages/*. Release staging (Nano Desktop) and the connected-host package
// share this module: they accept one artifact set written by
// scripts/pack-packages.mjs, tie it to the Nano Harness source commit, and
// install exactly that build. Published npm packages are used only for
// third-party dependencies, so a stock Pi can never be installed in its place.
import { createHash } from "node:crypto";
import { lstatSync, mkdirSync, readFileSync, readdirSync, realpathSync, writeFileSync } from "node:fs";
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { gunzipSync } from "node:zlib";

export const FORK_ENGINE = "@earendil-works/pi-coding-agent";
const SCOPE = "@earendil-works/";
const TARBALL_NAME = /^[a-z0-9][a-z0-9._-]*\.tgz$/i;
// Dependency fields that npm installs; fork packages declare no others.
const INSTALLED_DEPENDENCIES = ["dependencies", "optionalDependencies"];
// npm's own key order, so a rewritten entry differs from the stock one only in where it is installed from.
const LOCK_FIELDS = ["license", "dependencies", "optionalDependencies", "peerDependencies",
  "peerDependenciesMeta", "bin", "engines", "os", "cpu"];

/** "fork" when package.json says so; a typo must never fall back to the stock engine. */
export function engineMode(manifest) {
  const engine = manifest.nano?.engine;
  if (engine === undefined) return "stock";
  if (engine !== "fork") throw new Error('package.json "nano.engine" must be "fork" when it is set.');
  return "fork";
}

function inside(child, parent) {
  const path = relative(parent, child);
  return path === "" || (!path.startsWith("..") && !isAbsolute(path));
}

function sha512(bytes) {
  return `sha512-${createHash("sha512").update(bytes).digest("base64")}`;
}

/** The regular files of an `npm pack` tarball (gzip + ustar), without extracting it. */
export function* packedFiles(bytes) {
  const tar = gunzipSync(bytes);
  for (let offset = 0; offset + 512 <= tar.length;) {
    const header = tar.subarray(offset, offset + 512);
    if (header.every((byte) => byte === 0)) return;
    const field = (start, end) => header.toString("utf8", start, end).replace(/\0[\s\S]*$/, "");
    const size = Number.parseInt(field(124, 136).trim() || "0", 8);
    if (!Number.isSafeInteger(size) || size < 0) throw new Error("Unreadable package tarball.");
    const prefix = field(345, 500);
    const name = prefix ? `${prefix}/${field(0, 100)}` : field(0, 100);
    const type = field(156, 157);
    const start = offset + 512;
    if (type === "0" || type === "") yield { name, data: tar.subarray(start, start + size) };
    offset = start + Math.ceil(size / 512) * 512;
  }
}

function packedManifest(bytes) {
  for (const { name, data } of packedFiles(bytes)) {
    if (name === "package/package.json") return JSON.parse(data.toString("utf8"));
  }
  throw new Error("The package tarball has no package/package.json.");
}

/**
 * Reads the manifest.json that scripts/package-artifacts.mjs writes. The checks
 * match its readArtifactSet (schema, duplicate names, tarballs inside the set,
 * sha512 integrity), and the tarball bytes that were hashed are kept so the
 * files that get installed are the files that were verified.
 */
export function readArtifactSet(manifestPath) {
  if (typeof manifestPath !== "string" || !isAbsolute(manifestPath)) {
    throw new Error("The artifact manifest must be an absolute path.");
  }
  const path = resolve(manifestPath);
  const directory = dirname(path);
  const manifest = JSON.parse(readFileSync(path, "utf8"));
  if (manifest.schemaVersion !== 1 || !Array.isArray(manifest.packages)) {
    throw new Error(`Unsupported package artifact manifest: ${path}`);
  }
  const names = new Set();
  const packages = manifest.packages.map((entry) => {
    if ([entry?.name, entry?.version, entry?.tarball, entry?.integrity].some((value) => typeof value !== "string")) {
      throw new Error(`Invalid package entry in artifact manifest: ${path}`);
    }
    if (names.has(entry.name)) throw new Error(`Duplicate package in artifact manifest: ${entry.name}`);
    names.add(entry.name);
    const tarballPath = resolve(directory, entry.tarball);
    if (!inside(tarballPath, directory) || !lstatSync(tarballPath, { throwIfNoEntry: false })?.isFile()) {
      throw new Error(`Missing package tarball for ${entry.name}: ${tarballPath}`);
    }
    const bytes = readFileSync(tarballPath);
    if (sha512(bytes) !== entry.integrity) {
      throw new Error(`Package tarball integrity mismatch for ${entry.name}: ${tarballPath}`);
    }
    return { ...entry, tarballPath, bytes };
  });
  return { manifestPath: path, directory, source: manifest.source, packages };
}

/**
 * The exact engine build: the artifact set must come from a clean checkout of
 * `commit` and provide every @earendil-works package that the engine needs, at
 * the engine version. Returns that closure (and nothing else) in name order.
 */
export function readForkEngine(manifestPath, { commit, version }) {
  if (!/^[0-9a-f]{40}$/.test(commit ?? "") || !/^\d+\.\d+\.\d+$/.test(version ?? "")) {
    throw new Error("The fork engine needs a full source commit and an exact Pi version.");
  }
  const set = readArtifactSet(manifestPath);
  if (set.source?.commit !== commit || set.source.dirty !== false) {
    throw new Error(`The artifact set must be built from a clean checkout of Nano Harness commit ${commit}.`);
  }
  const available = new Map(set.packages.map((entry) => [entry.name, entry]));
  const closure = new Map();
  const queue = [FORK_ENGINE];
  while (queue.length > 0) {
    const name = queue.shift();
    if (closure.has(name)) continue;
    const entry = available.get(name);
    if (!entry) throw new Error(`The artifact set does not contain ${name}.`);
    const manifest = packedManifest(entry.bytes);
    if (manifest.name !== name || manifest.version !== entry.version) {
      throw new Error(`The ${name} tarball does not match its artifact manifest entry.`);
    }
    if (entry.version !== version) {
      throw new Error(`${name} is ${entry.version} in the artifact set; Nano Harness uses Pi ${version}.`);
    }
    closure.set(name, {
      name, version: entry.version, integrity: entry.integrity, file: basename(entry.tarballPath),
      bytes: entry.bytes, manifest,
    });
    if (!TARBALL_NAME.test(closure.get(name).file)) throw new Error(`Unsupported tarball name for ${name}.`);
    for (const field of INSTALLED_DEPENDENCIES) {
      for (const [dependency, spec] of Object.entries(manifest[field] ?? {})) {
        if (!dependency.startsWith(SCOPE)) continue;
        if (spec !== version) throw new Error(`${name} must depend on ${dependency} ${version}, not ${spec}.`);
        queue.push(dependency);
      }
    }
  }
  const packages = [...closure.values()].sort((left, right) => left.name.localeCompare(right.name));
  const fingerprint = createHash("sha256").update(JSON.stringify(
    [commit, version, packages.map(({ name, integrity }) => [name, integrity])],
  )).digest("hex");
  return { commit, version, packages, fingerprint };
}

function lockedPackage(lock, from, dependency) {
  return lock.packages[`${from}/node_modules/${dependency}`] ?? lock.packages[`node_modules/${dependency}`];
}

function lockName(key) {
  const marker = "node_modules/";
  const index = key.lastIndexOf(marker);
  return index === -1 ? undefined : key.slice(index + marker.length);
}

function lockEntry(pkg) {
  const entry = { version: pkg.version, resolved: `file:fork/${pkg.file}`, integrity: pkg.integrity };
  for (const field of LOCK_FIELDS) {
    if (pkg.manifest[field] === undefined) continue;
    entry[field] = field === "bin" && typeof pkg.manifest.bin === "string"
      ? { [pkg.name.split("/").at(-1)]: pkg.manifest.bin }
      : pkg.manifest[field];
  }
  return entry;
}

/**
 * The shrinkwrap for the verified build. It starts from the published, locked
 * third-party tree and replaces only the engine packages with the artifact
 * tarballs (a file: location plus the artifact integrity). Every third-party
 * dependency of those packages must already be locked at its exact version, so
 * a registry package that was never reviewed cannot enter through the fork.
 */
export function forkShrinkwrap(lock, engine) {
  if (lock.lockfileVersion !== 3 || typeof lock.packages !== "object" || lock.packages === null) {
    throw new Error("The Nano lockfile must use lockfileVersion 3.");
  }
  if (lock.packages[""]?.dependencies?.[FORK_ENGINE] !== engine.version) {
    throw new Error(`The Nano lockfile must depend on ${FORK_ENGINE} ${engine.version}.`);
  }
  const keys = new Set(engine.packages.map((pkg) => `node_modules/${pkg.name}`));
  for (const key of Object.keys(lock.packages)) {
    if (lockName(key)?.startsWith(SCOPE) && !keys.has(key)) {
      throw new Error(`The Nano lockfile has ${key}, which is not part of the verified engine build.`);
    }
  }
  const packages = { ...lock.packages };
  for (const pkg of engine.packages) {
    const key = `node_modules/${pkg.name}`;
    if (lock.packages[key]?.version !== pkg.version) {
      throw new Error(`The Nano lockfile does not pin ${pkg.name} ${pkg.version}.`);
    }
    for (const field of INSTALLED_DEPENDENCIES) {
      for (const [dependency, spec] of Object.entries(pkg.manifest[field] ?? {})) {
        if (dependency.startsWith(SCOPE)) continue;
        if (lockedPackage(lock, key, dependency)?.version !== spec) {
          throw new Error(`The Nano lockfile does not pin ${dependency} ${spec}, which ${pkg.name} needs. Regenerate it from the verified build.`);
        }
      }
    }
    packages[key] = lockEntry(pkg);
  }
  return { ...lock, packages };
}

function receiptFor(engine, root) {
  return {
    schemaVersion: 1,
    commit: engine.commit,
    engine: { name: FORK_ENGINE, version: engine.version, root },
    packages: Object.fromEntries(engine.packages.map(({ name, version, integrity }) => [name, { version, integrity }])),
  };
}

/**
 * After npm has installed the tree, prove that every @earendil-works package in
 * it is one of the artifact tarballs, at the top level, and that no other copy
 * exists. npm records where each package came from in node_modules/.package-lock.json.
 */
export function auditForkInstall(directory, engine) {
  const modules = join(directory, "node_modules");
  const installed = JSON.parse(readFileSync(join(modules, ".package-lock.json"), "utf8")).packages ?? {};
  const wanted = new Map(engine.packages.map((pkg) => [pkg.name, pkg]));
  for (const [key, entry] of Object.entries(installed)) {
    const name = lockName(key);
    if (!name?.startsWith(SCOPE)) continue;
    const pkg = wanted.get(name);
    if (!pkg || key !== `node_modules/${name}` || entry.version !== pkg.version
      || entry.integrity !== pkg.integrity || entry.resolved !== `file:fork/${pkg.file}`) {
      throw new Error(`Installed ${key} does not come from the verified Nano Harness build.`);
    }
  }
  for (const pkg of engine.packages) {
    const manifest = JSON.parse(readFileSync(join(modules, ...pkg.name.split("/"), "package.json"), "utf8"));
    if (!installed[`node_modules/${pkg.name}`] || manifest.name !== pkg.name || manifest.version !== pkg.version) {
      throw new Error(`${pkg.name} is missing from the installed Nano Harness engine.`);
    }
  }
  const present = readdirSync(join(modules, SCOPE)).sort();
  const expected = engine.packages.map((pkg) => pkg.name.slice(SCOPE.length)).sort();
  if (present.join("\n") !== expected.join("\n")) {
    throw new Error("The installed Nano Harness engine has packages outside the verified build.");
  }
}

/**
 * Installs the verified engine into `directory`, which must already hold the
 * package.json to install. `install` runs `npm ci` there; it is injected so
 * Desktop staging can use its own Node and npm. The receipt records what was
 * installed and where, next to cli.js, so the launcher can refuse any other
 * engine at run time. The launcher requires the receipt when the package.json
 * beside it lists the receipt, so that listing is added if it is not there yet
 * (Desktop stages a copy of the pinned package.json).
 */
export function installForkEngine({ directory, engine, lock, install, receiptPath }) {
  const manifest = JSON.parse(readFileSync(join(directory, "package.json"), "utf8"));
  if (manifest.dependencies?.[FORK_ENGINE] !== engine.version) {
    throw new Error(`package.json must depend on ${FORK_ENGINE} ${engine.version}.`);
  }
  const archives = join(directory, "fork");
  mkdirSync(archives);
  for (const pkg of engine.packages) writeFileSync(join(archives, pkg.file), pkg.bytes, { flag: "wx" });
  // "wx": a stock lockfile that was copied here first must stop the release.
  writeFileSync(join(directory, "npm-shrinkwrap.json"), `${JSON.stringify(forkShrinkwrap(lock, engine), null, 2)}\n`, { flag: "wx" });
  install();
  auditForkInstall(directory, engine);
  const root = relative(dirname(receiptPath), join(directory, "node_modules", FORK_ENGINE)).split(sep).join("/");
  if (isAbsolute(root)) throw new Error("The engine receipt must sit on the same drive as the engine.");
  writeFileSync(receiptPath, `${JSON.stringify(receiptFor(engine, root), null, 2)}\n`, { flag: "wx" });
  const shippedPath = join(dirname(receiptPath), "package.json");
  const shipped = JSON.parse(readFileSync(shippedPath, "utf8"));
  if (!shipped.files?.includes(basename(receiptPath))) {
    const files = [...(shipped.files ?? []), basename(receiptPath)];
    writeFileSync(shippedPath, `${JSON.stringify({ ...shipped, files }, null, 2)}\n`);
  }
}

/**
 * Run-time guard. With a receipt next to the launcher, the engine that Node
 * resolved must be the one the release installed, not a Pi found further up
 * the directory tree. Without a receipt (a development checkout) it does nothing.
 */
export function assertForkEngineLocation(receiptUrl, engineEntryUrl, required = false) {
  let text;
  try {
    text = readFileSync(receiptUrl, "utf8");
  } catch (error) {
    if (error.code === "ENOENT" && !required) return;
    if (error.code === "ENOENT") throw new Error("This Nano Harness release is missing its fork engine receipt.");
    throw error;
  }
  const receipt = JSON.parse(text);
  const root = receipt.engine?.root;
  if (receipt.schemaVersion !== 1 || typeof root !== "string" || isAbsolute(root)) {
    throw new Error("The Nano Harness engine receipt is not valid.");
  }
  const expected = realpathSync.native(resolve(dirname(fileURLToPath(receiptUrl)), root));
  const actual = realpathSync.native(fileURLToPath(engineEntryUrl));
  const manifest = JSON.parse(readFileSync(join(expected, "package.json"), "utf8"));
  if (!inside(actual, expected) || manifest.version !== receipt.engine.version) {
    throw new Error("Nano Harness found a Pi engine that is not its verified fork build.");
  }
}

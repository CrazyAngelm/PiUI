import assert from "node:assert/strict";
import { link, mkdir, mkdtemp, readFile, realpath, rm, rmdir, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { importNanoSession } from "./nano-session-import.mjs";

const NATIVE_ID = "60a6a348-d505-4a80-983a-8bc16e20d178";

async function fixture(t) {
  const root = await mkdtemp(join(await realpath(tmpdir()), "nano-import-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const transferDirectory = join(root, "transfer");
  const verifiedPiPackage = join(root, "package");
  const project = join(transferDirectory, "project");
  const checkpoint = join(transferDirectory, "checkpoint.jsonl");
  await mkdir(project, { recursive: true });
  await mkdir(join(verifiedPiPackage, "dist"), { recursive: true });
  const packageJson = join(verifiedPiPackage, "package.json");
  await writeFile(packageJson, JSON.stringify({ name: "@earendil-works/pi-coding-agent", version: "1.5.2", type: "module" }));
  // Filesystem admission tests should never invoke the SDK write path.
  await writeFile(join(verifiedPiPackage, "dist", "index.js"), "export const CURRENT_SESSION_VERSION = 3;");
  await writeFile(checkpoint, [
    { type: "session", version: 3, id: NATIVE_ID },
    { type: "message", id: "1", message: { role: "user", content: "fixture" } },
  ].map(JSON.stringify).join("\n") + "\n");
  return { root, project, packageJson, checkpoint, transferDirectory, verifiedPiPackage, expectedNativeId: NATIVE_ID };
}

test("does not replace a prepared destination", async t => {
  const input = await fixture(t);
  const sessions = join(input.transferDirectory, "sessions");
  await mkdir(sessions);
  const existing = join(sessions, "existing.jsonl");
  await writeFile(existing, "prior session");
  await assert.rejects(importNanoSession(input), { code: "EEXIST" });
  assert.equal(await readFile(existing, "utf8"), "prior session");
});

test("refuses a linked project directory", async t => {
  const input = await fixture(t);
  const outside = join(input.root, "outside");
  await mkdir(outside);
  await rmdir(input.project);
  await symlink(outside, input.project, process.platform === "win32" ? "junction" : "dir");
  await assert.rejects(importNanoSession(input), /unsafe filesystem entry/);
  await assert.rejects(readFile(join(input.transferDirectory, "sessions")), { code: "ENOENT" });
});

test("refuses a hard-linked checkpoint", async t => {
  const input = await fixture(t);
  await link(input.checkpoint, join(input.root, "outside.jsonl"));
  await assert.rejects(importNanoSession(input), /unsafe filesystem entry/);
});

test("refuses another session's checkpoint and malformed records", async t => {
  const input = await fixture(t);
  await assert.rejects(importNanoSession({ ...input, expectedNativeId: "another-session" }), /does not match/);
  await writeFile(input.checkpoint, (await readFile(input.checkpoint, "utf8")) + '{"type":"message"');
  await assert.rejects(importNanoSession(input), SyntaxError);
});

test("refuses a runtime version outside the verified import contract", async t => {
  const input = await fixture(t);
  await writeFile(input.packageJson, JSON.stringify({ name: "@earendil-works/pi-coding-agent", version: "1.4.0" }));
  await assert.rejects(importNanoSession(input), /runtime version cannot import/);
});

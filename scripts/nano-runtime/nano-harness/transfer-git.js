// Restore authenticated Git metadata without checking out repository files.
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";

export async function restoreGit(project, stage, manifest, bundle, indexPatch) {
  const template = join(stage, "empty-git-template");
  await mkdir(template, { mode: 0o700 });
  const emptyConfig = join(stage, "empty-git-config");
  await writeFile(emptyConfig, "", { flag: "wx", mode: 0o600 });
  const environment = Object.fromEntries(
    Object.entries(process.env).filter(([name]) => !name.toUpperCase().startsWith("GIT_")),
  );
  Object.assign(environment, {
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_CONFIG_GLOBAL: emptyConfig,
    GIT_ALLOW_PROTOCOL: "",
    GIT_TERMINAL_PROMPT: "0",
    GIT_OPTIONAL_LOCKS: "0",
  });
  const git = (args, output) => invokeGit(project, template, environment, args, output);
  const objectFormat = manifest.head.length === 40 ? "sha1" : "sha256";
  await git(["init", "--quiet", "--template=" + template, "--object-format=" + objectFormat]);
  if (manifest.branch !== null) await git(["check-ref-format", manifest.branch]);
  await git(["bundle", "verify", bundle]);
  await git(["bundle", "unbundle", bundle]);
  // The bundle command verifies prerequisites and unpacks objects. Standalone
  // unbundle does not ask index-pack to run Git's strict object checks.
  await git(["fsck", "--strict", "--full", "--no-reflogs"]);

  let type = "";
  await git(["cat-file", "-t", manifest.head], data => { type += data; });
  if (type.trim() !== "commit") throw new Error("The Git checkpoint HEAD is not a commit.");
  await git(["rev-list", "--objects", "--missing=error", manifest.head, "--"]);
  if (manifest.branch !== null) {
    await git(["update-ref", manifest.branch, manifest.head]);
    await git(["symbolic-ref", "HEAD", manifest.branch]);
  } else {
    await git(["update-ref", "--no-deref", "HEAD", manifest.head]);
  }
  await git(["read-tree", manifest.head]);
  if (indexPatch) await git(["apply", "--cached", "--binary", "--", indexPatch]);
  const indexHash = createHash("sha256");
  await git(["ls-files", "--stage", "-z"], data => indexHash.update(data));
  if (indexHash.digest("hex") !== manifest.indexSha256) {
    throw new Error("The restored Git index does not match the checkpoint.");
  }
}

function invokeGit(cwd, template, env, args, output) {
  return new Promise((resolve, reject) => {
    const child = spawn("git", [
      "--no-pager", "-c", "core.hooksPath=" + template, "-c", "core.fsmonitor=false",
      "-c", "core.autocrlf=false", "-c", "core.protectNTFS=true", "-c", "core.protectHFS=true",
      "-c", "core.fsync=all", "-c", "core.fsyncMethod=fsync", ...args,
    ], { cwd, env, windowsHide: true, stdio: ["ignore", output ? "pipe" : "ignore", "ignore"] });
    if (output) {
      child.stdout.on("data", output);
    }
    child.on("error", () => reject(new Error("Git is unavailable for the checkpoint.")));
    child.on("close", code => {
      if (code === 0) resolve();
      else reject(new Error("Git rejected the checkpoint."));
    });
  });
}

import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { harnessFiles } from './harness-files.mjs';

const [checkout, commit] = process.argv.slice(2);
if (!checkout || !/^[0-9a-f]{40}$/.test(commit ?? '')) {
  throw new Error('Usage: node scripts/nano-runtime/sync-harness.mjs <NanoHarness checkout> <full commit>');
}

const git = (...args) => execFileSync('git', ['-C', resolve(checkout), ...args], { windowsHide: true });
const read = (name) => git('show', `${commit}:nano/${name}`);
const manifest = JSON.parse(read('package.json').toString('utf8'));
if (manifest.name !== '@nanoagents/nano-harness' || !/^\d+\.\d+\.\d+$/.test(manifest.version)) {
  throw new Error('The selected commit does not contain a versioned Nano Harness package.');
}
const files = new Map(harnessFiles(manifest).map((name) => [name, read(name)]));

const destination = fileURLToPath(new URL('./nano-harness/', import.meta.url));
mkdirSync(destination, { recursive: true });
const sha256 = Object.fromEntries([...files].map(([name, data]) => {
  writeFileSync(resolve(destination, name), data);
  return [name, createHash('sha256').update(data).digest('hex')];
}));
writeFileSync(resolve(destination, 'source.json'), JSON.stringify({ commit, version: manifest.version, sha256 }, null, 2) + '\n');

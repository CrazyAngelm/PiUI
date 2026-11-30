import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { harnessEngine, harnessFiles } from './harness-files.mjs';
import { readForkRelease } from './stage.mjs';

const commit = 'a'.repeat(40);
const files = ['cli.js', 'launch.js', 'LICENSE', 'npm-shrinkwrap.json'];
const forkFiles = [...files, 'engine-guard.js', 'fork-engine.mjs'];
const absolute = join(tmpdir(), 'artifacts', 'manifest.json');

test('the engine is stock unless the package declares exactly "fork"', () => {
  assert.equal(harnessEngine({}), 'stock');
  assert.equal(harnessEngine({ nano: {} }), 'stock');
  assert.equal(harnessEngine({ nano: { engine: 'fork' } }), 'fork');
  for (const engine of ['stock', 'Fork', 'frok', null]) {
    assert.throws(() => harnessEngine({ nano: { engine } }), /unknown engine/);
  }
});

test('a fork package must name the files that verify and guard its engine', () => {
  assert.deepEqual(harnessFiles({ files }), ['package.json', ...files]);
  assert.deepEqual(harnessFiles({ nano: { engine: 'fork' }, files: forkFiles }), ['package.json', ...forkFiles]);
  assert.throws(() => harnessFiles({ nano: { engine: 'fork' }, files }), /complete standalone files/);
  assert.throws(() => harnessFiles({ nano: { engine: 'fork' }, files: files.concat('fork-engine.mjs') }), /complete standalone files/);
});

test('release staging takes the engine from verified artifacts or stops', async () => {
  const directory = mkdtempSync(join(tmpdir(), 'piui-fork-release-'));
  try {
    // The pinned module is imported by file URL, so a stand-in shows what staging asks of it.
    writeFileSync(join(directory, 'fork-engine.mjs'),
      'export function readForkEngine(manifest, options) { return { manifest, ...options, fingerprint: "f" }; }\n');
    const pin = { commit };
    const fork = { nano: { engine: 'fork' } };
    const call = (packageJson, env) => readForkRelease(directory, packageJson, pin, '1.5.2', env);

    assert.equal(await call({}, {}), null);
    assert.equal(await call({}, { PIUI_NANO_FORK_ARTIFACTS: '' }), null);
    await assert.rejects(call({}, { PIUI_NANO_FORK_ARTIFACTS: absolute }), /does not declare the fork engine/);

    await assert.rejects(call(fork, {}), /needs its fork engine.*PIUI_NANO_FORK_ARTIFACTS/s);
    await assert.rejects(call(fork, { PIUI_NANO_FORK_ARTIFACTS: '' }), /needs its fork engine/);
    await assert.rejects(call(fork, { PIUI_NANO_FORK_ARTIFACTS: 'manifest.json' }), /absolute path/);
    await assert.rejects(call(fork, {}), new RegExp(commit));

    const release = await call(fork, { PIUI_NANO_FORK_ARTIFACTS: absolute });
    assert.deepEqual(release.engine, { manifest: absolute, commit, version: '1.5.2', fingerprint: 'f' });
    assert.equal(typeof release.fork.readForkEngine, 'function');
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

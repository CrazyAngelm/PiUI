// "fork" means the Pi engine is built from the Nano Harness repository's own
// packages; any other declared value is an error, never a quiet fallback to
// the published engine.
export function harnessEngine(manifest) {
  const engine = manifest.nano?.engine;
  if (engine === undefined) return 'stock';
  if (engine !== 'fork') throw new Error('The Nano Harness package declares an unknown engine.');
  return 'fork';
}

export function harnessFiles(manifest) {
  const files = manifest.files;
  const required = ['cli.js', 'launch.js', 'LICENSE', 'npm-shrinkwrap.json',
    ...(harnessEngine(manifest) === 'fork' ? ['engine-guard.js', 'fork-engine.mjs'] : [])];
  if (!Array.isArray(files)
      || !files.every((name) => typeof name === 'string'
        && /^[a-z0-9][a-z0-9._-]*$/i.test(name) && name.toLowerCase() !== 'package.json')
      || new Set(files.map((name) => name.toLowerCase())).size !== files.length
      || !required.every((name) => files.includes(name))) {
    throw new Error('The Nano Harness package must name its complete standalone files.');
  }
  return ['package.json', ...files];
}

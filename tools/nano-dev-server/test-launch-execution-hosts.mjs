// Starts the synthetic Nano development server with the execution-host relay for
// a Rust test (crates/piui-nano/src/execution_work/tests/dev_relay.rs).
//
//   node test-launch-execution-hosts.mjs --stdin-lifecycle
//
// It listens on 127.0.0.1 with a free port, prints one JSON line
// `{"origin":"http://127.0.0.1:<port>"}`, and stops when its stdin closes (the
// test ends or dies) or on SIGINT/SIGTERM, so a crashed test leaves no server.
// Without `--stdin-lifecycle` it only prints this note and exits 0: the name
// matches `node --test` discovery, and an accidental run must not hang.
// Everything is synthetic and in memory; nothing here reads a credential.

import { startNanoDevServer } from './server.mjs';

if (!process.argv.includes('--stdin-lifecycle')) {
  console.log('Test launcher of the synthetic Nano server. Pass --stdin-lifecycle to start it.');
  process.exit(0);
}

const server = await startNanoDevServer({ port: 0, plan: 'paid', credits: 100, executionHosts: true });
process.stdout.write(`${JSON.stringify({ origin: server.origin })}\n`);

let stopping = false;
const stop = () => {
  if (stopping) return;
  stopping = true;
  void server.close().then(() => process.exit(0));
};
process.stdin.on('end', stop);
process.stdin.on('close', stop);
process.stdin.on('error', stop);
process.stdin.resume();
process.on('SIGINT', stop);
process.on('SIGTERM', stop);

// The host passes a trusted native executable and a fresh absent UUID.
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";

const [program, sessionId, ...args] = process.argv.slice(2);
const agent = spawn(program, args, { stdio: ["pipe", "pipe", "ignore"], windowsHide: true });
const lines = createInterface({ input: agent.stdout, crlfDelay: Infinity });
const messages = lines[Symbol.asyncIterator]();
agent.on("error", () => lines.close());
agent.stdin.on("error", () => lines.close());

async function request(id, method, params) {
  agent.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
  while (true) {
    const { value, done } = await messages.next();
    if (done) return undefined;
    const response = JSON.parse(value);
    if (response.id === id) return response;
  }
}

try {
  const hello = await request(1, "initialize", {
    protocolVersion: 1,
    clientCapabilities: {},
    clientInfo: { name: "piui-native-preflight", version: "1" },
  });
  if (hello?.result?.protocolVersion !== 1 || hello.result.agentCapabilities?.loadSession !== true) {
    process.exitCode = 1;
  } else {
    const probe = await request(2, "session/load", { sessionId, cwd: process.cwd(), mcpServers: [] });
    if (probe?.error?.code !== -32002) process.exitCode = 1;
  }
} catch {
  process.exitCode = 1;
} finally {
  lines.close();
  agent.stdin.end();
  agent.kill();
}

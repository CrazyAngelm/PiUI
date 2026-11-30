import { readFileSync } from "node:fs";
import { assertForkEngineLocation } from "./fork-engine.mjs";

// Runs after launch.js has chosen the command and before the engine entry is
// evaluated. A release installs fork-engine.json next to this file.
try {
  const manifest = JSON.parse(readFileSync(new URL("./package.json", import.meta.url), "utf8"));
  assertForkEngineLocation(
    new URL("./fork-engine.json", import.meta.url),
    import.meta.resolve("@earendil-works/pi-coding-agent/rpc-entry"),
    manifest.files?.includes("fork-engine.json"),
  );
} catch (error) {
  console.error(error.message);
  process.exit(2);
}

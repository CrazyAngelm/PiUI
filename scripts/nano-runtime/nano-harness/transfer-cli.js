import { parseArgs } from "node:util";
import { importWebDialog } from "./import-web-dialog.js";
import { prepareTransfer, TransferError } from "./transfer.js";

const [command, ...args] = process.argv.slice(2);
try {
  const result = command === "import-web-dialog" ? await importDialog(args) : await prepare(args);
  console.log(JSON.stringify(result));
} catch (error) {
  const message = command === "import-web-dialog" ? "The Nano Web dialog could not be imported."
    : "The Nano transfer could not be prepared.";
  console.error(error instanceof TransferError ? error.message : message);
  process.exitCode = 2;
}

async function prepare([operation, ...args]) {
  if (operation !== "prepare") throw new TransferError("Use nano-harness transfer prepare.");
  const { values } = parseArgs({
    args,
    options: { root: { type: "string" }, id: { type: "string" }, "manifest-sha256": { type: "string" } },
  });
  if (!values.root || !values.id || !values["manifest-sha256"]) {
    throw new TransferError("Transfer preparation needs --root, --id and --manifest-sha256.");
  }
  return prepareTransfer({ root: values.root, transferId: values.id, manifestSha256: values["manifest-sha256"] });
}

async function importDialog(args) {
  const { values, positionals } = parseArgs({
    args, allowPositionals: true, options: { output: { type: "string" } },
  });
  if (positionals.length !== 1 || !values.output) {
    throw new TransferError("Use nano-harness import-web-dialog <archive> --output <existing-directory>.");
  }
  return importWebDialog(positionals[0], values.output);
}

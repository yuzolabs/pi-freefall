import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { homedir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

const agentDir = process.env.PI_CODING_AGENT_DIR || join(homedir(), ".pi", "agent");
const computer = process.env.COMPUTER_USE_EXTENSION ||
  join(agentDir, "npm/node_modules/pi-agent-computer-use/src/index.ts");
const cli = process.env.PI_CLI || join(process.env.APPDATA || homedir(),
  "npm/node_modules/@earendil-works/pi-coding-agent/dist/cli.js");

const pi = spawn(process.execPath, [
  cli, "--mode", "rpc", "--offline", "--no-session", "--no-approve",
  "--no-extensions", "--no-mcp", "--no-skills", "--no-themes",
  "--no-context-files", "--no-prompt-templates", "--tools", "tool_search,computer_*",
  "-e", "builtin:tool-search", "-e", computer, "-e", "./tests/rpc-observer.mjs",
], {
  cwd: fileURLToPath(new URL("../", import.meta.url)),
  stdio: ["pipe", "pipe", "inherit"],
  timeout: 20000,
});
const exit = new Promise(resolve => pi.once("exit", resolve));
const lines = createInterface({ input: pi.stdout, crlfDelay: Infinity });
const send = message => pi.stdin.write(JSON.stringify(message) + "\n");

async function receive(kind) {
  for (;;) {
    const { value, done } = await stream.next();
    assert(!done, `Pi stopped while waiting for ${kind}`);
    const event = JSON.parse(value);
    if (event.type === "extension_ui_request" && event.method === "setStatus") continue;
    if (event.type === "response") assert(event.success, event.error);
    assert.equal(event.method ?? event.command, kind);
    return event;
  }
}

const stream = lines[Symbol.asyncIterator]();
try {
  const { active, registered } = JSON.parse((await receive("notify")).message);
  assert.deepEqual(active, ["tool_search"]);
  assert.deepEqual(registered.filter(name => !name.startsWith("computer_")), active);
  for (const name of ["read", "search", "delete", "click", "type"]) {
    assert(registered.includes("computer_" + name), `Missing computer_${name}`);
  }
  console.log("Registered:", registered.join(", "));

  const approve = await receive("confirm");
  assert.equal(approve.title, "Approve");
  send({ type: "extension_ui_response", id: approve.id, confirmed: true });
  const cancel = await receive("confirm");
  assert.equal(cancel.title, "Cancel");
  send({ type: "abort" });
  await receive("abort");
  send({ type: "extension_ui_response", id: cancel.id, cancelled: true });
  assert.deepEqual(JSON.parse((await receive("notify")).message), {
    approved: true, cancelled: false,
  });

  send({ type: "get_state" });
  const { data } = await receive("get_state");
  assert.equal(data.isStreaming, false);
  assert.equal(data.messageCount, 0);
  pi.stdin.end();
  assert.equal(await exit, 0);
  console.log("PASS: confirm, abort acknowledgement, explicit cancel, idle get_state");
} finally {
  if (pi.exitCode === null) pi.kill();
}

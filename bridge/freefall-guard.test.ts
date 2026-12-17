import assert from "node:assert/strict";
import { test } from "node:test";
import guard from "./freefall-guard.ts";

const window = "computer:local/w1ab";
const click = { window, target: "1:a" };
const success = { outcome: "delivered", effect: "applied" };

function session(mode?: string, confirm = async () => true) {
  const hooks = new Map<string, (event: unknown, ctx: unknown) => unknown>();
  let active: string[] = [];
  let controller = new AbortController();
  const prompts: string[] = [];
  const previous = process.env.FREEFALL_MODE;
  if (mode === undefined) delete process.env.FREEFALL_MODE;
  else process.env.FREEFALL_MODE = mode;
  try {
    guard({
      on: (name: string, handler: (event: unknown, ctx: unknown) => unknown) =>
        hooks.set(name, handler),
      getActiveTools: () => active,
      setActiveTools: (names: string[]) => {
        active = names;
      },
    } as unknown as Parameters<typeof guard>[0]);
  } finally {
    if (previous === undefined) delete process.env.FREEFALL_MODE;
    else process.env.FREEFALL_MODE = previous;
  }
  function emit(name: string, event: unknown = {}, hasUI = true) {
    const handler = hooks.get(name);
    assert.ok(handler);
    return handler(event, {
      hasUI,
      signal: controller.signal,
      ui: {
        setStatus: (key: string, value: string) => {
          assert.equal(key, "freefall-guard");
          assert.equal(
            value,
            mode === "drive" || mode === "dry-run" ? mode : "guide",
          );
        },
        confirm: (title: string, message: string) => {
          prompts.push(`${title} ${message}`);
          return confirm();
        },
      },
    });
  }
  emit("session_start");
  emit("before_agent_start");
  emit("agent_start");
  return {
    active,
    prompts,
    call: (
      toolName: string,
      input: unknown,
      parentToolCallId?: string,
      hasUI = true,
      toolCallId = "a",
    ) =>
      emit(
        "tool_call",
        { toolName, input, parentToolCallId, toolCallId },
        hasUI,
      ),
    result: (structuredContent: unknown, toolCallId = "a", isError = false) =>
      emit("tool_result", {
        toolName: "computer_click",
        toolCallId,
        structuredContent,
        isError,
      }),
    abort: () => controller.abort(),
    end: () => emit("agent_end"),
    resume: () => {
      controller = new AbortController();
      emit("agent_start");
    },
    start: () => {
      controller = new AbortController();
      const prompt = emit("before_agent_start");
      emit("agent_start");
      return prompt;
    },
  };
}

function blocked(result: unknown) {
  assert.ok(
    result &&
      typeof result === "object" &&
      "block" in result &&
      result.block === true,
  );
}

for (const mode of [undefined, "invalid", "guide", "dry-run"]) {
  test(`${mode} allows only local window observation`, async () => {
    const s = session(mode);
    assert.deepEqual(s.active, ["computer_search", "computer_read"]);
    assert.ok(
      JSON.stringify(s.start()).includes(
        mode === "dry-run" ? "Dry-run" : "Guide",
      ),
    );
    assert.equal(
      await s.call("computer_search", {
        path: "computer:machine/local/windows",
        query: "Notes",
      }),
      undefined,
    );
    assert.equal(await s.call("computer_read", { path: window }), undefined);
    blocked(await s.call("computer_click", click));
    blocked(await s.call("computer_window", { window, action: "claim" }));
    assert.equal(s.prompts.length, 0);
  });
}

test("unknown, nested, non-window and compound actions never reach confirmation", async () => {
  const s = session("drive");
  for (const tool of [
    "bash",
    "read",
    "codemode",
    "tool_search",
    "computer_files",
    "computer_browser",
    "computer_timeline",
    "computer_open",
    "computer_delete",
    "computer_new",
  ])
    blocked(await s.call(tool, click));
  for (const path of [
    "file.txt",
    "computer:local/d1ab",
    "computer:remote/w1ab",
    `${window}?force=true`,
    `${window}/crop`,
  ])
    blocked(await s.call("computer_read", { path }));
  blocked(await s.call("computer_read", { path: window, views: ["sequence"] }));
  blocked(
    await s.call("computer_search", {
      path: "computer:machine/local/apps",
      query: "",
    }),
  );
  blocked(await s.call("computer_window", { window, action: "move" }));
  blocked(await s.call("computer_click", { ...click, count: 2 }));
  blocked(
    await s.call("computer_click", { ...click, target: "getByRole('button')" }),
  );
  blocked(await s.call("computer_click", click, "parent"));
  blocked(await s.call("computer_read", { path: window }, "parent"));
  blocked(await s.call("computer_click", click, undefined, false));
  assert.equal(s.prompts.length, 0);
});

test("typing needs confirmation for one local window and plain text only", async () => {
  const s = session("drive");
  const input = { window, text: "こんにちは" };
  for (const invalid of [
    { ...input, submit: true },
    { ...input, replace: true },
    { ...input, window: "computer:remote/w1ab" },
    { ...input, text: "a\nb" },
    { ...input, text: "x".repeat(2001) },
  ])
    blocked(await s.call("computer_type", invalid));
  assert.equal(s.prompts.length, 0);
  assert.equal(await s.call("computer_type", input), undefined);
  assert.ok(s.prompts[0]?.includes(JSON.stringify(input)));
  blocked(await s.call("computer_type", input));
  blocked(await session("guide").call("computer_type", input));
  blocked(
    await session("drive", async () => false).call("computer_type", input),
  );
});

test("a confirmed click authorizes one call, not the next", async () => {
  const s = session("drive");
  assert.equal(await s.call("computer_click", click), undefined);
  assert.ok(s.prompts[0]?.includes(JSON.stringify(click)));
  blocked(await s.call("computer_click", click));
  s.result(success, "unrelated");
  blocked(await s.call("computer_click", click));
  s.result(success);
  assert.equal(
    await s.call("computer_window", { window, action: "claim" }),
    undefined,
  );
  assert.equal(s.prompts.length, 2);
});

test("denied, missing and throwing confirmations fail closed", async () => {
  for (const confirm of [
    async () => false,
    async () => {
      throw Error("disconnected");
    },
  ]) {
    const s = session("drive", confirm);
    blocked(await s.call("computer_click", click));
    blocked(await s.call("computer_window", { window, action: "release" }));
  }
});

test("unknown, missing or erroneous receipts stop mutations across turns", async () => {
  for (const receipt of [
    undefined,
    { outcome: "unknown", effect: "unknown" },
    { outcome: "delivered", effect: "unknown" },
    success,
  ]) {
    const s = session("drive");
    assert.equal(await s.call("computer_click", click), undefined);
    s.result(receipt, "a", receipt === success);
    s.start();
    blocked(await s.call("computer_click", click));
    assert.equal(await s.call("computer_read", { path: window }), undefined);
    assert.equal(s.prompts.length, 1);
  }
});

test("abort blocks observations and invalidates a late approval", async () => {
  const s = session("drive");
  const pending = s.call("computer_click", click);
  s.abort();
  blocked(await pending);
  blocked(await s.call("computer_read", { path: window }));
  blocked(await s.call("computer_click", click));
  assert.equal(s.prompts.length, 1);
  s.start();
  assert.equal(await s.call("computer_click", click), undefined);
});

test("confirmation cannot authorize changed arguments", async () => {
  const s = session("drive");
  const input = { ...click };
  const pending = s.call("computer_click", input);
  input.target = "1:b";
  blocked(await pending);
});

test("an old approval cannot authorize or clear a newer pending call", async () => {
  const s = session("drive");
  const stale = s.call("computer_click", click);
  s.end();
  s.start();
  const current = s.call("computer_click", click);
  blocked(await stale);
  assert.equal(await current, undefined);
  blocked(await s.call("computer_window", { window, action: "claim" }));
});

test("a retry cannot repeat a mutation under a new ID or reordered arguments", async () => {
  const s = session("drive");
  assert.equal(await s.call("computer_click", click), undefined);
  s.result(success);
  s.end();
  s.resume();
  blocked(
    await s.call(
      "computer_click",
      { target: click.target, window },
      undefined,
      true,
      "b",
    ),
  );
  assert.equal(s.prompts.length, 1);
  s.start();
  assert.equal(await s.call("computer_click", click), undefined);
});

test("missing results keep mutations blocked even in a new prompt", async () => {
  const s = session("drive");
  assert.equal(await s.call("computer_click", click), undefined);
  s.end();
  s.start();
  s.result(success);
  blocked(await s.call("computer_window", { window, action: "claim" }));
});

test("non-object tool inputs are blocked without throwing", async () => {
  const s = session("drive");
  for (const input of [null, "computer:local/w1ab", [window]]) {
    blocked(await s.call("computer_read", input));
    blocked(await s.call("computer_click", input));
  }
  assert.equal(s.prompts.length, 0);
});

test("closed applied receipt clears pending state", async () => {
  const s = session("drive");
  assert.equal(await s.call("computer_click", click), undefined);
  s.result({ outcome: "closed", effect: "applied" });
  s.start();
  assert.equal(
    await s.call("computer_window", { window, action: "claim" }),
    undefined,
  );
  assert.equal(s.prompts.length, 2);
});

test("refused not-applied error clears pending while unknown error stops mutations", async () => {
  const refused = session("drive");
  assert.equal(await refused.call("computer_click", click), undefined);
  refused.result({ outcome: "refused", effect: "not-applied" }, "a", true);
  refused.start();
  assert.equal(
    await refused.call("computer_window", { window, action: "claim" }),
    undefined,
  );
  assert.equal(refused.prompts.length, 2);

  const unknown = session("drive");
  assert.equal(await unknown.call("computer_click", click), undefined);
  unknown.result({ outcome: "unknown", effect: "unknown" }, "a", true);
  unknown.start();
  blocked(await unknown.call("computer_window", { window, action: "claim" }));
  assert.equal(unknown.prompts.length, 1);
});

import assert from "node:assert/strict";
import test from "node:test";
import { api } from "../src/api.ts";

test("a gutter token supplies coordinates without changing the navigation action", async (t) => {
  const invoke = t.mock.fn(async () => ({ kind: "locations", items: [] }));
  globalThis.window = { __TAURI_INTERNALS__: { invoke } };
  t.after(() => Reflect.deleteProperty(globalThis, "window"));
  const token = { kind: "method", line: 13, column: 9, length: 6, declaration: true, definition: false };

  for (const kind of ["definition", "declaration", "implementation"]) {
    await api.language("/workspace", kind, "/workspace/time.h", "void Update();", token);
    const [command, payload] = invoke.mock.calls.at(-1).arguments;
    assert.equal(command, "language_request");
    assert.deepEqual(payload, {
      root: "/workspace",
      query: { kind, path: "/workspace/time.h", contents: "void Update();", line: 13, column: 9 },
    });
  }
});

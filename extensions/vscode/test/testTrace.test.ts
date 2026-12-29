import { expect, test } from "bun:test";
import { formatTestTrace } from "../src/testTrace";

test("formats Blood VM frames, locals, and execution events in compiler order", () => {
  const trace = formatTestTrace({
    frames: [{ symbol: "app:app.check", locals: [{ name: "seed", value: "42" }] }],
    history: [{ step: 6, kind: "Call", symbol: "app:app.check" },
      { step: 8, kind: { Branch: { to_bb: 1 } }, symbol: "app:app.check" }],
  });
  expect(trace).toContain("app:app.check\n    seed = 42");
  expect(trace).toContain('6 Call app:app.check\n  8 {"Branch":{"to_bb":1}} app:app.check');
});

test("does not print a trace for a compiler result without frames or events", () => {
  expect(formatTestTrace({ frames: [], history: [] })).toBeUndefined();
});

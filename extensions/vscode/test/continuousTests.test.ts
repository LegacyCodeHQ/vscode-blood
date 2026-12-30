import { expect, test } from "bun:test";
import { changedTestFiles, continuousTests, continuousTestSelection } from "../src/continuousTests";

const listing = (evaluated: string, choices: { name: string; depth: number }[] = []) =>
  JSON.stringify({ listing: true, scope: "Reaching", ok: true, evaluated, choices });

test("a saved dependency selects tests through indirect callers", async () => {
  const args: string[][] = [];
  const result = await continuousTestSelection(async command => {
    args.push(command);
    return listing("new", [{ name: "app.reaches indirectly", depth: 2 }]);
  }, ["src/leaf.blood"], "old");
  expect(args).toEqual([["test", "--list", "--json", "--all-reaching", "./src/leaf.blood"]]);
  expect(result).toEqual({ evaluated: "new", names: ["app.reaches indirectly"] });
});

test("a comment-only save skips the run when the compiler snapshot is unchanged", async () => {
  const result = await continuousTestSelection(
    async () => listing("same", [{ name: "app.reaches indirectly", depth: 2 }]), ["leaf.blood"], "same",
  );
  expect(result).toEqual({ evaluated: "same", names: [] });
});

test("a syntax error requests all selected project tests and invalidates the baseline", async () => {
  const result = await continuousTestSelection(async () => JSON.stringify({
    listing: true, scope: "Workspace", ok: false, evaluated: "old", choices: [],
    refusals: [{ name: "request", why: "syntax error" }],
  }), ["leaf.blood"], "old");
  expect(result).toEqual({});
});

test("an unused file and an incomplete compiler response have different outcomes", async () => {
  const unused = {
    listing: true, scope: "Reaching", ok: false, evaluated: "new", choices: [],
    refusals: [{ name: "", why: "no matching tests" }],
  };
  expect(await continuousTestSelection(async () => JSON.stringify(unused), ["unused.blood"], "old"))
    .toEqual({ evaluated: "new", names: [] });
  expect(await continuousTestSelection(
    async () => JSON.stringify({ ...unused, refusals: [] }), ["unused.blood"], "old",
  )).toEqual({});
});

test("a manifest save reruns the project even if the reported snapshot is unchanged", async () => {
  const result = await continuousTestSelection(async args => {
    expect(args).toEqual(["test", "--list", "--json"]);
    return JSON.stringify({ listing: true, scope: "Workspace", ok: true, evaluated: "same", choices: [] });
  }, ["app/package.blood"], "same");
  expect(result).toEqual({ evaluated: "same" });
});

test("ignores unchanged files reported alongside a real save", async () => {
  const files = new Map([["package.blood", "a"], ["leaf.blood", "b"], ["tests.blood", "c"]]);
  const previous = new Map(files);
  files.set("leaf.blood", "updated");
  const read = async (file: string) => files.get(file);
  expect([...await changedTestFiles(files.keys(), previous, read)]).toEqual(["leaf.blood"]);
  expect([...await changedTestFiles(files.keys(), previous, read)]).toEqual([]);
  files.delete("tests.blood");
  expect([...await changedTestFiles(["tests.blood"], previous, read)]).toEqual(["tests.blood"]);
});

test("coalesces edits during a run and never starts another run before it finishes", async () => {
  const runs: string[][] = [];
  let finishFirst!: () => void;
  let secondStarted!: () => void;
  const first = new Promise<void>(resolve => { finishFirst = resolve; });
  const second = new Promise<void>(resolve => { secondStarted = resolve; });
  const watch = continuousTests(async paths => {
    runs.push([...paths]);
    if (runs.length === 1) await first;
    else secondStarted();
  }, 1);
  try {
    watch.start();
    watch.changed("a.blood");
    watch.changed("a.blood");
    watch.changed("b.blood");
    await Bun.sleep(10);
    expect(runs).toEqual([[]]);
    finishFirst();
    await second;
    expect(runs).toEqual([[], ["a.blood", "b.blood"]]);
  } finally {
    finishFirst();
    await watch.stop();
  }
});

test("cancellation clears queued changes", async () => {
  const runs: string[][] = [];
  const watch = continuousTests(async paths => { runs.push([...paths]); }, 1);
  watch.start();
  watch.changed("a.blood");
  await watch.stop();
  await Bun.sleep(10);
  expect(runs).toEqual([[]]);
});

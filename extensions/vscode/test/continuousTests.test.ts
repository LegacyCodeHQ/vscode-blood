import { expect, test } from "bun:test";
import { continuousTests } from "../src/continuousTests";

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

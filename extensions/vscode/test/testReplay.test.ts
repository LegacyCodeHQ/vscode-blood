import { expect, test } from "bun:test";
import { recordTestReplay, replayTestArguments, replayTestCommand } from "../src/testReplay";

test("replays the original tape or Blood's reduced tape explicitly", () => {
  const replay = recordTestReplay({
    original: "bt1_25_replaydemo.shrinks a draw_7_471",
    reduced: "bt1_25_replaydemo.shrinks a draw_7_10",
  }, "vm", {});
  expect(replayTestArguments(replay, "original")).toEqual([
    "--replay", "bt1_25_replaydemo.shrinks a draw_7_471", "--engine", "vm",
  ]);
  expect(replayTestArguments(replay, "reduced")).toEqual([
    "--replay", "bt1_25_replaydemo.shrinks a draw_7_10", "--engine", "vm",
  ]);
  expect(replayTestArguments(replay, "original", true)).toEqual([
    "--replay", "bt1_25_replaydemo.shrinks a draw_7_10",
  ]);
});

test("requires a real reduced witness for a smallest-input replay", () => {
  const original = "bt1_20_replaydemo.seed only_7";
  const replay = recordTestReplay({ original, reduced: "invalid" }, "native", {});
  expect(replayTestArguments(replay, "reduced")).toBeUndefined();
  expect(replayTestArguments(replay, "original")).toEqual(["--replay", original, "--engine", "native"]);
  expect(recordTestReplay({ original: "", reduced: "invalid" }, undefined, {})).toBeUndefined();
  expect(replayTestArguments(undefined, "original")).toBeUndefined();
});

test("keeps the reported native execution settings in a replay", () => {
  const original = "bt1_20_replaydemo.seed only_7";
  const guarded = recordTestReplay({ original }, "guarded", { release: true, guard: "underflow" });
  expect(replayTestArguments(guarded, "original")).toEqual([
    "--replay", original, "--engine", "native", "--release", "--guard=underflow",
  ]);
  const sanitized = recordTestReplay({ original }, "native", { sanitizer: "asan" });
  expect(replayTestArguments(sanitized, "original")).toEqual([
    "--replay", original, "--engine", "native", "--asan",
  ]);
});

test("copies either replay command with its witness and recorded execution options", () => {
  const replay = recordTestReplay({ original: "bt1_17_fixture.it's loud_7_31", reduced: "bt1_17_fixture.it's loud_7_10" }, "vm", {});
  expect(replayTestCommand(replay, "original", "darwin")).toBe(
    "blood test --replay 'bt1_17_fixture.it'\\''s loud_7_31' --engine vm");
  expect(replayTestCommand(replay, "reduced", "win32")).toBe(
    "blood test --replay 'bt1_17_fixture.it''s loud_7_10' --engine vm");
});

test("does not offer a terminal command for a missing reduced input", () => {
  const replay = recordTestReplay({ original: "bt1_12_fixture.seed_7" }, "native", { sanitizer: "asan" });
  expect(replayTestCommand(replay, "original", "linux")).toBe(
    "blood test --replay 'bt1_12_fixture.seed_7' --engine native --asan");
  expect(replayTestCommand(replay, "reduced", "linux")).toBeUndefined();
});

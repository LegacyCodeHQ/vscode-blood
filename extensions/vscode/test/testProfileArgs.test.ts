import { expect, test } from "bun:test";
import { fixedTestProfiles, testProfileArgs } from "../src/testProfileArgs";

test("offers optimized and guard-page runs with separate Blood test flags", () => {
  expect(fixedTestProfiles).toContainEqual({ name: "Run Optimized", args: ["--release"] });
  expect(fixedTestProfiles).toContainEqual({ name: "Run with Guard Pages", args: ["--guard"] });
});

test("accepts a Blood u64 seed without losing precision", () => {
  expect(testProfileArgs("seed", " 0 ")).toEqual(["--seed", "0"]);
  expect(testProfileArgs("seed", "18446744073709551615")).toEqual(["--seed", "18446744073709551615"]);
  expect(testProfileArgs("seed", "18446744073709551616")).toBeUndefined();
  expect(testProfileArgs("seed", "-1")).toBeUndefined();
  expect(testProfileArgs("seed", "2s")).toBeUndefined();
});

test("passes a positive candidate count or time budget as one argument", () => {
  expect(testProfileArgs("fuzz", "50")).toEqual(["--fuzz", "50"]);
  expect(testProfileArgs("fuzz", "30s")).toEqual(["--fuzz", "30s"]);
  expect(testProfileArgs("fuzz", "0s")).toBeUndefined();
  expect(testProfileArgs("fuzz", "2 --update")).toBeUndefined();
});

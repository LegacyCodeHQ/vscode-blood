import { expect, test } from "bun:test";
import { fixedTestProfiles, testProfileArgs } from "../src/testProfileArgs";

test("offers optimized and guard-page runs with separate Blood test flags", () => {
  expect(fixedTestProfiles).toContainEqual({ name: "Run Optimized", args: ["--release"] });
  expect(fixedTestProfiles).toContainEqual({ name: "Run with Guard Pages", args: ["--guard"] });
});

test("offers one Blood sanitizer per Test Explorer profile", () => {
  expect(fixedTestProfiles).toContainEqual({ name: "Run with AddressSanitizer", args: ["--asan"] });
  expect(fixedTestProfiles).toContainEqual({ name: "Run with ThreadSanitizer", args: ["--tsan"] });
  expect(fixedTestProfiles).toContainEqual({ name: "Run with UndefinedBehaviorSanitizer", args: ["--ubsan"] });
});

test("accepts a Blood u64 seed without losing precision", () => {
  expect(testProfileArgs("seed", " 0 ")).toEqual(["--seed", "0"]);
  expect(testProfileArgs("seed", "18446744073709551615")).toEqual(["--seed", "18446744073709551615"]);
  expect(testProfileArgs("seed", "18446744073709551616")).toBeUndefined();
  expect(testProfileArgs("seed", "-1")).toBeUndefined();
  expect(testProfileArgs("seed", "2s")).toBeUndefined();
});

test("passes a seed count or start and count as one argument", () => {
  expect(testProfileArgs("seeds", " 200 ")).toEqual(["--seeds", "200"]);
  expect(testProfileArgs("seeds", "42:200")).toEqual(["--seeds", "42:200"]);
  expect(testProfileArgs("seeds", "0:1")).toEqual(["--seeds", "0:1"]);
  expect(testProfileArgs("seeds", "18446744073709551615")).toEqual(["--seeds", "18446744073709551615"]);
  expect(testProfileArgs("seeds", "18446744073709551615:1")).toEqual(["--seeds", "18446744073709551615:1"]);
});

test("rejects empty counts, invalid syntax, and spans outside the u64 range", () => {
  for (const input of ["", "0", "42:0", "-1", "42:", ":2", "1:2:3", "2s", "42: 2", "42:2 --update",
    "18446744073709551616", "18446744073709551616:1", "18446744073709551615:2", "0:18446744073709551616"]) {
    expect(testProfileArgs("seeds", input)).toBeUndefined();
  }
});

test("passes a positive candidate count or time budget as one argument", () => {
  expect(testProfileArgs("fuzz", "50")).toEqual(["--fuzz", "50"]);
  expect(testProfileArgs("fuzz", "30s")).toEqual(["--fuzz", "30s"]);
  expect(testProfileArgs("fuzz", "0s")).toBeUndefined();
  expect(testProfileArgs("fuzz", "2 --update")).toBeUndefined();
});

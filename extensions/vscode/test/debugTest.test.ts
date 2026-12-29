import { expect, test } from "bun:test";
import { parseTestExecutable, supportsTestExport, testExportArguments } from "../src/debugTest";

test("detects the advertised test export option", () => {
  expect(supportsTestExport("usage: blood test [--emit-exe PATH]")).toBe(true);
  expect(supportsTestExport("flags: --emit-exe=VAL")).toBe(true);
  expect(supportsTestExport("usage: blood test [--trace TEST]")).toBe(false);
  expect(supportsTestExport("flags: --emit-executable-other")).toBe(false);
});

test("passes the selected qualified test name and seed as separate arguments", () => {
  expect(testExportArguments("/tmp/out", "app.suite's case", "42")).toEqual([
    "test", "--json", "--emit-exe", "/tmp/out", "--seed", "42", "app.suite's case",
  ]);
  expect(testExportArguments("/tmp/out", "app.plain")).toEqual([
    "test", "--json", "--emit-exe", "/tmp/out", "app.plain",
  ]);
  expect(() => testExportArguments("/tmp/out", "app.plain", "-1")).toThrow(/seed/);
});

test("uses the compiler's launch arguments and refuses a different executable or test", () => {
  const report = { ok: true, name: "app.case", program: "/tmp/out", args: ["0", "42"], cwd: "/project" };
  expect(parseTestExecutable(JSON.stringify(report), "/tmp/out", "app.case"))
    .toEqual({ args: ["0", "42"], cwd: "/project" });
  expect(() => parseTestExecutable(JSON.stringify(report), "/tmp/other", "app.case")).toThrow(/launch/);
  expect(() => parseTestExecutable(JSON.stringify(report), "/tmp/out", "app.other")).toThrow(/launch/);
  expect(() => parseTestExecutable(JSON.stringify({
    ok: false, refusals: [{ why: "test requires the VM" }],
  }), "/tmp/out", "app.case")).toThrow("test requires the VM");
});

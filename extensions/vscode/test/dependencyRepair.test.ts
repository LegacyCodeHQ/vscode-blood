import { expect, test } from "bun:test";
import { dependencyRepairFromCheck, dependencyRepairFromDiagnostic } from "../src/dependencyRepair";

const coldCache = "package.lock: fixturedep (blake3:0123): missing or invalid package provenance receipt for fixturedep; run blood pkg fetch";
const missingLock = "package.lock: external dependency 'fixturedep' in package 'app' (package.blood) needs blood pkg lock";
const changedPin = "package.lock: `fixturedep` exceeds its package.blood edge: the commit pin";

function diagnostic(message: string) {
  return { source: "blood", code: "manifest_refused", message: "rejected manifest_refused: " + message };
}

test("maps compiler lock diagnostics to the matching repair task", () => {
  expect(dependencyRepairFromDiagnostic(diagnostic(coldCache))).toBe("pkg-fetch");
  expect(dependencyRepairFromDiagnostic(diagnostic(missingLock))).toBe("pkg-lock");
  expect(dependencyRepairFromDiagnostic(diagnostic(changedPin))).toBe("pkg-lock");
});

test("offers to lock a newly declared dependency missing from an existing lockfile", () => {
  expect(dependencyRepairFromDiagnostic(diagnostic(
    "package.lock: `fixturedep` exceeds its package.blood edge: the dep has no locked entry",
  ))).toBe("pkg-lock");
});

test("reads the same repairs from a frozen check on compilers without a manifest diagnostic", () => {
  expect(dependencyRepairFromCheck({ ok: false, error: "workspace_refused", message: coldCache })).toBe("pkg-fetch");
  expect(dependencyRepairFromCheck({ ok: false, error: "workspace_refused", message: changedPin })).toBe("pkg-lock");
  expect(dependencyRepairFromCheck({ ok: true, error: "workspace_refused", message: changedPin })).toBeUndefined();
  expect(dependencyRepairFromCheck({ ok: false, error: "unknown_flag", message: changedPin })).toBeUndefined();
});

test("does not treat authorization errors or unrelated diagnostics as repair requests", () => {
  expect(dependencyRepairFromDiagnostic({ ...diagnostic(coldCache), source: "Blood lint" })).toBeUndefined();
  expect(dependencyRepairFromDiagnostic({ ...diagnostic(missingLock), code: "typed_hole" })).toBeUndefined();
  expect(dependencyRepairFromDiagnostic(diagnostic("package.lock: `fixturedep` exceeds its package.blood edge: allow_ffi"))).toBeUndefined();
  expect(dependencyRepairFromDiagnostic(diagnostic("package.lock: dependency pins, capabilities or FFI rejected; run blood pkg fetch"))).toBeUndefined();
  expect(dependencyRepairFromDiagnostic(diagnostic("package.lock: `fixturedep` exceeds its package.blood edge: the ref pin (expected refs/tags/v0.0.27; run blood pkg update)"))).toBeUndefined();
  expect(dependencyRepairFromDiagnostic(diagnostic("main.blood: " + coldCache))).toBeUndefined();
});

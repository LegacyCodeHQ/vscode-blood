import { expect, test } from "bun:test";
import { isCachedPackageSource } from "../src/packageSourcePath";

const hash = "1".repeat(64);

test("recognizes compiler-managed cached sources in default and configured locations", () => {
  expect(isCachedPackageSource(`/tmp/blood/v1/pkgs/${hash}/src/lib.blood`, undefined)).toBe(true);
  expect(isCachedPackageSource(`/tmp/custom cache/${hash}/lib.blood`, "/tmp/custom cache")).toBe(true);
});

test("does not remap editable definitions, other cache entries or files outside an explicit cache", () => {
  expect(isCachedPackageSource("/project/src/lib.blood", undefined)).toBe(false);
  expect(isCachedPackageSource("/tmp/blood/v1/pkgs/unverified/lib.blood", undefined)).toBe(false);
  expect(isCachedPackageSource(`/tmp/custom cache-other/${hash}/lib.blood`, "/tmp/custom cache")).toBe(false);
  expect(isCachedPackageSource(`/tmp/custom cache/${hash}/package.lock`, "/tmp/custom cache")).toBe(false);
});

import { expect, test } from "bun:test";
import { lengthFixOffset } from "../src/lengthFix";

const diagnostic = {
  source: "blood",
  code: "unknown_field",
  message: "rejected unknown_field: no `length` field on this type\nhint: call `.len()` to get the length",
};

test("the compiler's length hint replaces only the member name", () => {
  expect(lengthFixOffset(diagnostic, "item.text.length", " }", 2, 2)).toBe("item.text.".length);
});

test("stale or unversioned diagnostics cannot offer the length fix", () => {
  expect(lengthFixOffset(diagnostic, "text.length", "", 3, 2)).toBeUndefined();
  expect(lengthFixOffset(diagnostic, "text.length", "", 3, undefined)).toBeUndefined();
});

test("unrelated diagnostics and changed source cannot offer the length fix", () => {
  expect(lengthFixOffset({ ...diagnostic, code: "type_mismatch" }, "text.length", "", 2, 2)).toBeUndefined();
  expect(lengthFixOffset({ ...diagnostic, source: "Blood lint" }, "text.length", "", 2, 2)).toBeUndefined();
  expect(lengthFixOffset({ ...diagnostic, message: "no `length` field" }, "text.length", "", 2, 2)).toBeUndefined();
  expect(lengthFixOffset(diagnostic, "text.len()", "", 2, 2)).toBeUndefined();
  expect(lengthFixOffset(diagnostic, "text.length", "s", 2, 2)).toBeUndefined();
  expect(lengthFixOffset(diagnostic, "text.length", "()", 2, 2)).toBeUndefined();
});

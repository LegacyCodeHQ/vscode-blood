import { expect, test } from "bun:test";
import { fieldFix } from "../src/fieldFix";

const diagnostic = {
  code: "missing_struct_field",
  source: "blood",
  message: "rejected missing_struct_field: size",
};

test("adds a missing field from the typed Blood 0.0.27 diagnostic", () => {
  const source = ".{ age: 1u64 }";
  const message = "rejected missing_struct_field: missing field `size: Option<u64>` in `compat.Required`";
  const fix = fieldFix({ ...diagnostic, message }, source, source, "", "  ", "\n");
  expect(fix?.text).toContain("size: $field_size,");
});

test("adds the reported field to a braced initializer, preserving comments", () => {
  const source = "User {\n        name: name // keep\n    }";
  expect(fieldFix(diagnostic, source, source, "    ", "    ", "\n")).toEqual({
    offset: source.lastIndexOf("\n") + 1,
    text: "        size: $field_size,\n",
  });
});

test("escapes reserved fields and chooses a unique hole in an empty inferred initializer", () => {
  const source = ".{}";
  const message = "rejected missing_struct_field: if";
  expect(fieldFix({ ...diagnostic, message }, source, source + " $field_if", "    ", "    ", "\n"))
    .toEqual({ offset: 2, text: "\n        r#if: $field_if_2,\n    " });
});

test("leaves unbraced variants, labeled arguments and unrelated diagnostics alone", () => {
  expect(fieldFix(diagnostic, ".Record", ".Record", "", "  ", "\n")).toBeUndefined();
  expect(fieldFix(diagnostic, "(name: name)", "(name: name)", "", "  ", "\n")).toBeUndefined();
  expect(fieldFix({ ...diagnostic, message: "rejected missing_struct_field: pkg.size" },
    "User {}", "User {}", "", "  ", "\n")).toBeUndefined();
});

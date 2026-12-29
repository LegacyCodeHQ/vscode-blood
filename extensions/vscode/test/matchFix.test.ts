import { expect, test } from "bun:test";
import { matchFix } from "../src/matchFix";

const diagnostic = {
  source: "blood",
  code: "non_exhaustive_match",
  message: "rejected non_exhaustive_match: no arm matches `No`, `Pair`; add an arm for each, or a `_ =>` arm",
};

test("adds all named variants after the existing arms and preserves comments and CRLF", () => {
  const source = "match choice {\r\n    .Yes => f() // keep\r\n  }";
  const result = matchFix(diagnostic, source, source, "  ", "  ", "\r\n");
  expect(result).toEqual({
    offset: source.lastIndexOf("\n") + 1,
    text: "    .No { .. } => $handle_No,\r\n    .Pair { .. } => $handle_Pair,\r\n",
  });
});

test("adds the remaining boolean arm without assuming how it should evaluate", () => {
  const source = "match flag { true => 1u64 }";
  const message = diagnostic.message.replace("`No`, `Pair`", "`false`");
  expect(matchFix({ ...diagnostic, message }, source, source + " $handle_false", "", "    ", "\n"))
    .toEqual({ offset: source.length - 1, text: "\n    _ => $handle_false_2,\n" });
});

test("skips matches whose diagnostic does not name all safely insertable variants", () => {
  const source = "match move choice { .Yes => f() }";
  const message = diagnostic.message.replace("a `_ =>` arm", "a binding arm such as `other =>` to consume it");
  expect(matchFix({ ...diagnostic, message }, source, source, "", "    ", "\n")).toBeUndefined();
  expect(matchFix(diagnostic, "catch { .Yes => f() }", source, "", "    ", "\n")).toBeUndefined();
  expect(matchFix(diagnostic, "match choice { .Yes => f()", source, "", "    ", "\n")).toBeUndefined();
});

import { expect, test } from "bun:test";
import { closingBraceIndent } from "../src/braceIndent";

test("aligns a closing brace with the innermost opening line", () => {
  const source = "fn smoke() {\r\n\tif true {\r\n\t\treturn\r\n\t\t}\r\n}";
  const to = source.indexOf("}");
  expect(closingBraceIndent(source, to + 1)).toEqual({ from: to - 2, to, text: "\t" });
});

test("ignores braces in comments and in ordinary, raw, triple and character literals", () => {
  const source = [
    "fn smoke() {", "    // }", '    let s = "{"', '    let r = r#"{"#',
    '    let block = """', "        {", '        """', "    let c = '{'", "    }",
  ].join("\n");
  const to = source.lastIndexOf("}");
  expect(closingBraceIndent(source, to + 1)).toEqual({ from: to - 4, to, text: "" });
});

test("ignores bare interpolation closers and respects nested code in interpolation", () => {
  const source = 'fn smoke() {\n    let s = "${ if true {\n        0\n        }\n        }"\n    }';
  const nested = source.indexOf("}");
  expect(closingBraceIndent(source, nested + 1)).toEqual({ from: nested - 8, to: nested, text: "    " });
  expect(closingBraceIndent(source, source.indexOf('}"') + 1)).toBeUndefined();
  expect(closingBraceIndent(source, source.length)).toMatchObject({ text: "" });
});

test("leaves inline braces, unmatched braces and braces in open literals alone", () => {
  const inline = "fn smoke() {\n    let n = if true { 0 }";
  expect(closingBraceIndent(inline, inline.length)).toBeUndefined();
  expect(closingBraceIndent("    }", 5)).toBeUndefined();
  const source = 'fn smoke() {\n    let s = r#"\n    }';
  expect(closingBraceIndent(source, source.length)).toBeUndefined();
});

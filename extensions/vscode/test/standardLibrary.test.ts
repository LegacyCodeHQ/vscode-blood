import { expect, test } from "bun:test";
import { standardLibrarySymbol, standardLibrarySource } from "../src/standardLibrarySource";

test("recognizes a fully qualified stdlib symbol under the cursor", () => {
  const line = "let json = std.json.encode(5u64)";
  expect(standardLibrarySymbol(line, 18)).toBe("std.json.encode");
  expect(standardLibrarySymbol(line, 2)).toBeUndefined();
  expect(standardLibrarySymbol("mystd.json.encode(5u64)", 15)).toBeUndefined();
  expect(standardLibrarySymbol("pkg.std.json.encode(5u64)", 15)).toBeUndefined();
});

test("verifies the compiler result and locates the declaration after its docs", () => {
  const result = {
    ok: true,
    name: "std.json.encode",
    hash: "0123456789abcdef",
    text: "namespace std;\n/// Encode JSON.\nfn encode<T>(x: T) -> str { x.to_json() }\n",
  };
  expect(standardLibrarySource(result, result.name)).toMatchObject({ line: 2, character: 3, text: result.text });
  expect(standardLibrarySource(result, "std.json.decode")).toBeUndefined();
  expect(standardLibrarySource({ ...result, ok: false }, result.name)).toBeUndefined();
});

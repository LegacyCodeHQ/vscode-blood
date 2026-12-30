import { expect, test } from "bun:test";
import { definitionAt, reachingTestNames } from "../src/reachingTests";

test("finds the definition containing the cursor using compiler source", () => {
  const body = "pub fn leaf() -> u64 {\r\n    42u64\r\n}";
  const source = `namespace demo;\r\n\r\n${body}\r\n\r\nfn neighbor() {}`;
  const definitions = [
    { name: "demo.leaf", text: `namespace demo;\n${body.replaceAll("\r\n", "\n")}` },
    { name: "demo.neighbor", text: "namespace demo;\nfn neighbor() {}" },
  ];
  expect(definitionAt(source, source.indexOf("42u64"), definitions)).toBe("demo.leaf");
  expect(definitionAt(source, source.indexOf("\r\n\r\n"), definitions)).toBeUndefined();
  expect(definitionAt(source, source.indexOf("neighbor"), definitions)).toBe("demo.neighbor");
});

test("refuses to use an ambiguous source match", () => {
  const text = "fn leaf() {}";
  const definitions = [{ name: "demo.leaf", text }];
  expect(definitionAt(`// ${text}\n${text}`, text.length + 5, definitions)).toBeUndefined();
  expect(definitionAt(text, 3, [...definitions, { name: "other.leaf", text }])).toBeUndefined();
});

test("keeps exactly the selected compiler cases and handles no matching tests", () => {
  expect(reachingTestNames({ listing: true, choices: [{ name: "demo.reaches leaf", depth: 2 }] }))
    .toEqual(["demo.reaches leaf"]);
  expect(reachingTestNames({ listing: true, choices: [], refusals: [{ why: "no matching tests" }] }))
    .toEqual([]);
  expect(() => reachingTestNames({ listing: true, choices: [], refusals: [{ why: "unknown test target" }] }))
    .toThrow("unknown test target");
});

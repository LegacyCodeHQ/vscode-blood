import { expect, test } from "bun:test";
import { scopedTestEntries, testRunSelection } from "../src/testSelection";

test("scopes a selection to its package directories and keeps exact test names", () => {
  expect(testRunSelection([
    { name: "app.first", target: "./packages/app/" },
    { name: "app.second case", target: "./packages/app/" },
    { name: "other.third", target: "./packages/other/" },
  ])).toEqual(["./packages/app/", "./packages/other/", "--exact", "-k", "app.first", "-k", "app.second case", "-k", "other.third"]);
});

test("preserves the whole-project selector when some tests have no package target", () => {
  expect(testRunSelection([{ name: "root.first" }, { name: "app.second", target: "./app/" }]))
    .toEqual(["--exact", "-k", "root.first", "-k", "app.second"]);
});

test("uses only successful Blood package listings for partial discovery", () => {
  expect(scopedTestEntries(JSON.stringify({
    ok: true,
    choices: [{ name: "app.first", path: "app/test.blood" }],
  }))).toEqual([{ name: "app.first", file: "app/test.blood" }]);
  expect(scopedTestEntries(JSON.stringify({ ok: false, choices: [], refusals: [{ why: "broken dependency" }] })))
    .toBeUndefined();
});

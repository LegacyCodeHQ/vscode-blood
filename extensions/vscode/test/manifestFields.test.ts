import { expect, test } from "bun:test";
import { manifestFieldAt, manifestFieldCompletions } from "../src/manifestFields";

test("offers unused keys for the current manifest record", () => {
  const source = 'Package {\n  name: "app"\n  ve\n  src: "src"\n}';
  const cursor = source.indexOf("ve") + 2;
  const result = manifestFieldCompletions("package.blood", source, cursor);
  expect(result?.fields).toContain("version");
  expect(result?.fields).not.toContain("name");
  expect(result?.fields).not.toContain("src");
  expect(result?.start).toBe(cursor - 2);
  expect(manifestFieldCompletions("main.blood", source, cursor)).toBeUndefined();
});

test("keeps dependency and workspace fields separate and avoids values and comments", () => {
  const source = 'Package { deps: [Dep { name: "dep", so }] }';
  const result = manifestFieldCompletions("package.blood", source, source.indexOf("so") + 2);
  expect(result?.fields).toContain("source");
  expect(result?.fields).not.toContain("entry");
  const workspace = 'Workspace {\n  // members\n  grants: [\n  ]\n  \n}';
  expect(manifestFieldCompletions("workspace.blood", workspace, workspace.indexOf("members"))).toBeUndefined();
  expect(manifestFieldCompletions("workspace.blood", workspace, workspace.indexOf("]"))).toBeUndefined();
  expect(manifestFieldCompletions("workspace.blood", workspace, workspace.lastIndexOf("}") - 1)?.fields).toContain("members");
});

test("shows field help only for actual manifest keys", () => {
  const source = 'Workspace { members: ["members"], toolchain: "0.0.26" }';
  expect(manifestFieldAt("workspace.blood", source, source.indexOf("members") + 2)?.description)
    .toContain("member");
  expect(manifestFieldAt("workspace.blood", source, source.lastIndexOf("members") + 2)).toBeUndefined();
});

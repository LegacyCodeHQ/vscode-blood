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

test("offers archive fields and explains checksum pins", () => {
  const ffi = 'Package { ffi: Ffi { ar } }';
  const archive = 'Package { ffi: Ffi { archives: [Archive { target: "aarch64-apple-darwin", sha256: "", u }] } }';
  expect(manifestFieldCompletions("package.blood", ffi, ffi.lastIndexOf("ar") + 2)?.fields).toContain("archives");
  expect(manifestFieldCompletions("package.blood", archive, archive.indexOf("u }") + 1)?.fields).toEqual(["url"]);
  expect(manifestFieldAt("package.blood", archive, archive.indexOf("sha256") + 2)?.description).toContain("SHA-256");
});

test("completes per-target link records and keeps legacy sections separate", () => {
  const ffi = 'Package { ffi: Ffi { li } }';
  const entry = 'Package { ffi: Ffi { links: [Link { libs: ["m"], ta }] } }';
  const legacy = 'Package { ffi: Ffi { macos: Link { li }, ar } }';
  const next = 'Package { ffi: Ffi { links: [], ar } }';
  expect(manifestFieldCompletions("package.blood", ffi, ffi.indexOf("li ") + 2)?.fields).toContain("links");
  const linkFields = manifestFieldCompletions("package.blood", entry, entry.indexOf("ta ") + 2)?.fields;
  expect(linkFields).toContain("target");
  expect(linkFields).toContain("ld_flags");
  expect(linkFields).not.toContain("libs");
  const legacyFields = manifestFieldCompletions("package.blood", legacy, legacy.indexOf("li ") + 2)?.fields;
  expect(legacyFields).toContain("libs");
  expect(legacyFields).not.toContain("target");
  expect(manifestFieldCompletions("package.blood", legacy, legacy.indexOf("ar ") + 2)?.fields).not.toContain("links");
  expect(manifestFieldCompletions("package.blood", next, next.indexOf("ar ") + 2)?.fields).not.toContain("macos");
  const written = entry.replace("ta }", 'target: "apple" }');
  expect(manifestFieldAt("package.blood", written, written.indexOf("target") + 2)?.description).toContain("apple");
});

test("offers grant source keys without suggesting dependency version pins", () => {
  const grant = 'Workspace { grants: [Grant { via: ["a", "b"], so }] }';
  const grantGit = 'Workspace { grants: [Grant { source: .Git { url: "https://example.org/project", p } }] }';
  const depGit = 'Package { deps: [Dep { source: .Git { url: "https://example.org/project", p } }] }';
  expect(manifestFieldCompletions("workspace.blood", grant, grant.indexOf("so }") + 2)?.fields).toContain("source");
  expect(manifestFieldCompletions("workspace.blood", grantGit, grantGit.indexOf("p }") + 1)?.fields).toEqual(["path"]);
  expect(manifestFieldCompletions("package.blood", depGit, depGit.indexOf("p }") + 1)?.fields).toContain("rev");
});

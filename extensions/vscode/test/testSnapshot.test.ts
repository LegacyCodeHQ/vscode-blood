import { expect, test } from "bun:test";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { isSnapshotMismatch, previewTestSnapshot } from "../src/testSnapshot";

const name = "snapdemo.selected snapshot";
const before = 'std.test.expect("new result", "old result")\n';
const after = 'std.test.expect("new result", "new result")\n';
const other = 'std.test.expect("new other", "old other")\n';
const update = JSON.stringify({
  picked: 1, choices: [{ name }],
  expect_notes: ["updated 1 expect snapshot(s) in 1 file(s) (all failing tests were expect-only updates; re-run to verify)"],
});
const verified = JSON.stringify({ picked: 1, passed: 1, choices: [{ name, observation: { stop: "Complete" } }] });

test("recognizes Blood's compact and multiline expected-text failures", () => {
  expect(isSnapshotMismatch('blood failure: assert failed in std.test.assert_eq_str (std/asserts.blood:118)\n"expect: new" != "expect: old"\n')).toBe(true);
  expect(isSnapshotMismatch("expect mismatch at main.blood:4:\n--- expected\n+++ actual\n-old\n+new")).toBe(true);
  expect(isSnapshotMismatch('blood failure: assert failed\n"new" != "old"')).toBe(false);
});

test("previews and verifies the selected test in a copy without editing the project", async () => {
  const root = await mkdtemp(join(tmpdir(), "blood-snapshot-test-"));
  try {
    await writeFile(join(root, "main.blood"), before + other);
    const runs: string[][] = [];
    const result = await previewTestSnapshot(root, name, async (args, cwd) => {
      expect(cwd).not.toBe(root);
      runs.push(args);
      if (args.includes("--update")) {
        await writeFile(join(cwd, "main.blood"), after + other);
        return update;
      }
      return verified;
    });
    expect(runs).toEqual([
      ["test", "--json", "--update", "--exact", "-k", name],
      ["test", "--json", "--exact", "-k", name],
    ]);
    expect(result).toEqual({ path: "main.blood", before: before + other, after: after + other });
    expect(await readFile(join(root, "main.blood"), "utf8")).toBe(before + other);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("rejects multiple snapshots, extra changed files, and a test that still fails after updating", async () => {
  const root = await mkdtemp(join(tmpdir(), "blood-snapshot-test-"));
  try {
    await writeFile(join(root, "main.blood"), before);
    await writeFile(join(root, "other.blood"), other);
    await expect(previewTestSnapshot(root, name, async (_args, cwd) => {
      await writeFile(join(cwd, "main.blood"), after);
      return update.replace("updated 1 expect", "updated 2 expect");
    })).rejects.toThrow("updated 2 expect");
    await expect(previewTestSnapshot(root, name, async (_args, cwd) => {
      await writeFile(join(cwd, "main.blood"), after);
      await writeFile(join(cwd, "other.blood"), after);
      return update;
    })).rejects.toThrow("Blood changed more than one source file");
    await expect(previewTestSnapshot(root, name, async (args, cwd) => {
      if (!args.includes("--update")) return JSON.stringify({ picked: 1, passed: 0, choices: [{ name }] });
      await writeFile(join(cwd, "main.blood"), after);
      return update;
    })).rejects.toThrow("still fails");
    expect(await readFile(join(root, "main.blood"), "utf8")).toBe(before);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

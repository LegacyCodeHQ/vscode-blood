import { constants } from "node:fs";
import { cp, lstat, mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, join, relative } from "node:path";

interface SnapshotReport {
  picked?: number;
  passed?: number;
  expect_notes?: string[];
  message?: string;
  choices?: { name: string; observation?: { stop: string } }[];
}

interface SnapshotChange {
  path: string;
  before: string;
  after: string;
}

export const SNAPSHOT_MESSAGE = "blood.snapshotMismatch";
const nonProjectDirectories = new Set([".git", ".blood", "node_modules", "target"]);
const oneSnapshot = /^updated 1 expect snapshot\(s\) in 1 file\(s\)(?: \(all failing tests were expect-only updates; re-run to verify\))?$/;

export function isSnapshotMismatch(detail: string | undefined): boolean {
  return !!detail && /^(?:"expect: [^\r\n]*" != "expect: |expect mismatch(?: at [^\r\n]+)?:)/m.test(detail);
}

export async function previewTestSnapshot(
  root: string,
  name: string,
  run: (args: string[], cwd: string) => Promise<string>,
): Promise<SnapshotChange> {
  const temporary = await mkdtemp(join(tmpdir(), "blood-snapshot-"));
  try {
    const copy = join(temporary, basename(root));
    const sources: string[] = [];
    await cp(root, copy, {
      recursive: true,
      mode: constants.COPYFILE_FICLONE,
      async filter(source) {
        const info = await lstat(source);
        if (info.isDirectory()) return source === root || !nonProjectDirectories.has(basename(source));
        if (!info.isFile()) return false;
        if (source.endsWith(".blood")) sources.push(relative(root, source));
        return true;
      },
    });
    const originals = new Map<string, string>();
    for (const source of sources) originals.set(source, await readFile(join(copy, source), "utf8"));

    const selection = ["--exact", "-k", name];
    const update = JSON.parse(await run(["test", "--json", "--update", ...selection], copy)) as SnapshotReport;
    if (update.picked !== 1 || update.choices?.length !== 1 || update.choices[0].name !== name ||
        update.expect_notes?.length !== 1 || !oneSnapshot.test(update.expect_notes[0])) {
      throw new Error(update.expect_notes?.join("\n") || update.message || "Blood did not update exactly one snapshot for this test.");
    }
    let change: SnapshotChange | undefined;
    for (const [path, before] of originals) {
      const after = await readFile(join(copy, path), "utf8");
      if (before === after) continue;
      if (change) throw new Error("Blood changed more than one source file.");
      change = { path, before, after };
    }
    if (!change) throw new Error("Blood did not change a source file.");

    const verification = JSON.parse(await run(["test", "--json", ...selection], copy)) as SnapshotReport;
    if (verification.picked !== 1 || verification.passed !== 1 || verification.choices?.length !== 1 ||
        verification.choices[0].name !== name || verification.choices[0].observation?.stop !== "Complete") {
      throw new Error("The selected Blood test still fails after updating the snapshot.");
    }
    return change;
  } finally {
    await rm(temporary, { recursive: true, force: true });
  }
}
